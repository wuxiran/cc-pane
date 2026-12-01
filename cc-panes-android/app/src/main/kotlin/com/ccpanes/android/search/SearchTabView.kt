package com.ccpanes.android.search

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.BackHand
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.Forum
import androidx.compose.material.icons.filled.Group
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Terminal
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.ccpanes.android.HomeDestination
import com.ccpanes.android.launch.ProjectMonogram
import com.ccpanes.android.mirror.ComputerChip
import com.ccpanes.android.mirror.IosText
import com.ccpanes.android.mirror.SearchField
import com.ccpanes.android.mirror.UnavailableView
import com.ccpanes.contacts.BotAvatar
import com.ccpanes.contacts.BotPresence
import com.ccpanes.core.AcpEngineStyle
import com.ccpanes.core.abbreviatePath
import com.ccpanes.core.design.CLIGlyph
import com.ccpanes.core.design.DK
import com.ccpanes.core.design.PhaseCapsule
import com.ccpanes.core.design.SectionLabel
import com.ccpanes.core.pathBasename
import com.ccpanes.local.ui.LocalChatIcon
import com.ccpanes.local.ui.LocalChip

/**
 * 搜索 tab：跨全部在线电脑统一搜对话 / Bot / 项目 / 终端会话，分组展示，
 * 点按切到对应 tab 并打开条目。空查询显示「需要你处理」。自带顶栏（标题 + 搜索框）。
 *
 * @param corpus 搜索语料（外壳每次重组时从 hub 现算：见 [UnifiedSearch.Corpus] 各字段的来源）。
 * @param showComputer 结果行是否标注所属电脑（保持连接的电脑多于一台）。
 * @param onOpen 点按结果（`router.open(destination)`）。
 * @param initialQuery 调试 `searchQuery <文本>` 预填查询。
 * @param actions 顶栏右侧的外壳按钮（各 tab 统一的电脑按钮）。
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SearchTabView(
    corpus: UnifiedSearch.Corpus,
    showComputer: Boolean,
    onOpen: (HomeDestination) -> Unit,
    modifier: Modifier = Modifier,
    initialQuery: String = "",
    actions: @Composable RowScope.() -> Unit = {},
) {
    var query by rememberSaveable { mutableStateOf(initialQuery) }
    val sections = UnifiedSearch.results(query, corpus)
    Scaffold(
        modifier = modifier,
        containerColor = DK.canvas,
        topBar = {
            Column(Modifier.background(DK.canvas)) {
                TopAppBar(
                    title = { Text("搜索", style = IosText.title2.copy(fontWeight = FontWeight.Bold)) },
                    actions = actions,
                    colors = TopAppBarDefaults.topAppBarColors(containerColor = DK.canvas, scrolledContainerColor = DK.canvas),
                )
                SearchField(
                    query, { query = it }, placeholder = "对话、Bot、项目、终端",
                    modifier = Modifier.fillMaxWidth().padding(start = DK.gutter, end = DK.gutter, bottom = 8.dp),
                )
            }
        },
    ) { padding ->
        Box(Modifier.padding(padding).fillMaxSize()) {
            LazyColumn(
                Modifier.fillMaxSize(),
                contentPadding = PaddingValues(start = DK.gutter, end = DK.gutter, top = 6.dp, bottom = 32.dp),
                verticalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                items(sections, key = { it.id }) { section ->
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        SectionLabel(
                            section.kind.title, Modifier.padding(horizontal = 4.dp), icon = section.kind.icon,
                            trailing = if (section.total > section.hits.size) "${section.hits.size} / ${section.total}" else "${section.total}",
                            tint = if (section.kind == UnifiedSearch.Kind.Attention) DK.colors.orange else DK.colors.secondary,
                        )
                        Column(Modifier.fillMaxWidth().background(DK.card, DK.cardShape)) {
                            section.hits.forEachIndexed { index, hit ->
                                if (index > 0) {
                                    HorizontalDivider(
                                        Modifier.padding(start = 62.dp), thickness = 0.5.dp,
                                        color = MaterialTheme.colorScheme.outlineVariant,
                                    )
                                }
                                SearchHitRow(
                                    hit, showComputer,
                                    Modifier.clickable { onOpen(hit.destination) }.padding(horizontal = 16.dp, vertical = 9.dp),
                                )
                            }
                        }
                    }
                }
            }
            if (sections.isEmpty()) {
                if (query.isBlank()) {
                    UnavailableView(
                        "搜索全部电脑", Icons.Filled.Search,
                        description = "对话、Bot、项目和终端会话；也可以输入电脑名，只看那台电脑上的内容",
                    )
                } else {
                    UnavailableView("没有“${query.trim()}”的结果", Icons.Filled.Search, description = "检查拼写或换一个关键词")
                }
            }
        }
    }
}

val UnifiedSearch.Kind.icon: ImageVector
    get() = when (this) {
        UnifiedSearch.Kind.Attention -> Icons.Filled.BackHand
        UnifiedSearch.Kind.Chats -> Icons.Filled.Forum
        UnifiedSearch.Kind.Bots -> Icons.Filled.Group
        UnifiedSearch.Kind.Projects -> Icons.Filled.Folder
        UnifiedSearch.Kind.Terminals -> Icons.Filled.Terminal
    }

/** 搜索结果行：类型图标 + 标题 + 副标题（所在电脑 / 项目 / 状态）。 */
@Composable
fun SearchHitRow(hit: UnifiedSearch.Hit, showComputer: Boolean, modifier: Modifier = Modifier) {
    Row(
        modifier.fillMaxWidth().semantics(mergeDescendants = true) {},
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        HitIcon(hit)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(
                    searchHitTitle(hit), style = IosText.body.copy(fontWeight = FontWeight.Medium),
                    maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
                )
                HitTrailing(hit)
            }
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                when {
                    hit is UnifiedSearch.Hit.Local -> LocalChip()
                    showComputer || hit is UnifiedSearch.Hit.Bot ->
                        ComputerChip(hit.tag.name, online = (hit as? UnifiedSearch.Hit.Bot)?.online ?: true)
                }
                Text(
                    searchHitSubtitle(hit), color = DK.colors.secondary, style = IosText.caption,
                    maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

@Composable
private fun HitIcon(hit: UnifiedSearch.Hit) {
    when (hit) {
        is UnifiedSearch.Hit.Chat -> CLIGlyph(hit.chat.engineId, size = 34.dp)
        is UnifiedSearch.Hit.Local -> LocalChatIcon(size = 34.dp)
        // 历史：同一图标压淡
        is UnifiedSearch.Hit.History -> CLIGlyph(hit.entry.engineId, Modifier.alpha(0.5f), size = 34.dp)
        is UnifiedSearch.Hit.Bot -> BotAvatar(hit.bot, size = 34.dp, presence = BotPresence.of(hit.bot, hit.online))
        is UnifiedSearch.Hit.Project -> ProjectMonogram(hit.project.displayName)
        is UnifiedSearch.Hit.Terminal -> CLIGlyph(hit.card.cliTool, size = 34.dp)
    }
}

fun searchHitTitle(hit: UnifiedSearch.Hit): String = when (hit) {
    is UnifiedSearch.Hit.Chat -> hit.chat.displayTitle
    is UnifiedSearch.Hit.Local -> hit.item.title
    is UnifiedSearch.Hit.History -> hit.entry.title.ifEmpty { "未命名对话" }
    is UnifiedSearch.Hit.Bot -> hit.bot.name
    is UnifiedSearch.Hit.Project -> hit.project.displayName
    is UnifiedSearch.Hit.Terminal -> hit.card.displayTitle
}

fun searchHitSubtitle(hit: UnifiedSearch.Hit): String = when (hit) {
    is UnifiedSearch.Hit.Chat ->
        listOfNotNull(AcpEngineStyle.label(hit.chat.engineId), hit.chat.cwd?.let(::pathBasename)).joinToString(" · ")
    is UnifiedSearch.Hit.Local -> hit.item.providerName + " · " + hit.item.modelId
    is UnifiedSearch.Hit.History -> "历史 · " + pathBasename(hit.entry.cwd)
    is UnifiedSearch.Hit.Bot -> hit.bot.personaSummary ?: AcpEngineStyle.label(hit.bot.engineId)
    is UnifiedSearch.Hit.Project -> {
        val path = abbreviatePath(hit.project.path)
        if (hit.workspace.displayName == hit.project.displayName) path else hit.workspace.displayName + " · " + path
    }
    is UnifiedSearch.Hit.Terminal -> listOfNotNull(hit.group, hit.card.projectName).filter { it.isNotEmpty() }.joinToString(" · ")
}

@Composable
private fun HitTrailing(hit: UnifiedSearch.Hit) {
    when (hit) {
        is UnifiedSearch.Hit.Chat -> (hit.chat.pendingPermissions ?: 0).takeIf { it > 0 }?.let { PendingCapsule(it) }
        is UnifiedSearch.Hit.Bot -> hit.bot.pendingPermissions.takeIf { it > 0 }?.let { PendingCapsule(it) }
        is UnifiedSearch.Hit.Terminal -> PhaseCapsule(hit.card.phase, text = hit.card.chat?.capsuleText)
        else -> {}
    }
}

@Composable
private fun PendingCapsule(n: Int) {
    Text(
        "$n 待审批", color = Color.White, style = IosText.caption2.copy(fontWeight = FontWeight.Bold), maxLines = 1,
        softWrap = false,
        modifier = Modifier.background(DK.colors.orange, CircleShape).padding(horizontal = 7.dp, vertical = 2.dp),
    )
}
