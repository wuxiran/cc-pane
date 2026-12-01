package com.ccpanes.android.launch

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Bolt
import androidx.compose.material.icons.filled.History
import androidx.compose.material.icons.filled.Layers
import androidx.compose.material.icons.filled.Replay
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ccpanes.android.mirror.IosText
import com.ccpanes.android.mirror.cliDisplayName
import com.ccpanes.core.APIError
import com.ccpanes.core.CliTool
import com.ccpanes.core.LaunchRecord
import com.ccpanes.core.LaunchTarget
import com.ccpanes.core.LaunchUnavailableError
import com.ccpanes.core.MirrorCard
import com.ccpanes.core.design.CLIGlyph
import com.ccpanes.core.design.DK
import com.ccpanes.core.design.PhaseCapsule
import com.ccpanes.core.design.SectionLabel
import com.ccpanes.core.design.pressableCard
import com.ccpanes.core.nonEmpty
import com.ccpanes.core.parseLooseISO8601
import com.ccpanes.core.shortRelative
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.launch

/**
 * 新建会话 sheet（底部 sheet：半屏 / 全屏）：落点头（默认工作空间，项目可选）+ 三个启动磁贴（Claude / Codex / 终端）
 * + 落点上正在运行的会话 + 最近可恢复的启动。
 * 与桌面一致：工作空间上启动 = 工作空间路径作 cwd；选了项目才落到项目目录。
 *
 * @param records 落点 → 可恢复的启动记录。
 * @param running 落点 → 正在运行的会话。
 * @param previews sessionId → 最近输出预览。
 * @param onOpen 点「正在运行」里的一张卡。
 * @param onLaunch 启动并跳转（参数是用户最终选的落点）；抛错时 sheet 内显示错误。成功后由调用方关掉 sheet。
 * @param onDismiss 用户取消 / 下滑关闭。
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun LaunchSheet(
    target: LaunchTarget,
    records: (LaunchTarget) -> List<LaunchRecord>,
    canWrite: Boolean,
    onLaunch: suspend (LaunchTarget, CliTool, String?) -> Unit,
    onDismiss: () -> Unit,
    running: (LaunchTarget) -> List<MirrorCard> = { emptyList() },
    previews: Map<String, String> = emptyMap(),
    onOpen: (MirrorCard) -> Unit = {},
) {
    val scope = rememberCoroutineScope()
    val sheetState = rememberModalBottomSheetState()
    var busy by remember { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    // 选中的项目 id（null = 工作空间）；初值取入口传进来的 target。
    var projectId by remember(target.id) { mutableStateOf(target.project?.id) }

    val current = target.with(project = projectId?.let { id -> target.workspace.projects.firstOrNull { it.id == id } })
    val launchable = canWrite && current.request != null
    val idle = busy == null
    val live = running(current)
    val recent = records(current)

    fun run(tool: CliTool, resumeId: String?) {
        if (busy != null) return
        busy = resumeId ?: tool.rawValue
        error = null
        scope.launch {
            try {
                onLaunch(current, tool, resumeId)
            } catch (e: CancellationException) {
                throw e
            } catch (_: APIError.Forbidden) {
                error = "远程只读模式已拦截。可在桌面端开启「允许已登录的远程会话写入」。"
            } catch (e: Exception) {
                error = e.message ?: e.toString()
            } finally {
                busy = null
            }
        }
    }

    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = sheetState, containerColor = DK.canvas) {
        Column(Modifier.fillMaxWidth()) {
            Box(Modifier.fillMaxWidth().padding(horizontal = 4.dp)) {
                TextButton(onClick = onDismiss, enabled = idle, modifier = Modifier.align(Alignment.CenterStart)) { Text("取消") }
                Text("新建会话", style = IosText.headline, modifier = Modifier.align(Alignment.Center))
                if (!idle) {
                    CircularProgressIndicator(
                        Modifier.align(Alignment.CenterEnd).padding(end = 16.dp).size(20.dp), strokeWidth = 2.dp,
                    )
                }
            }
            Column(
                Modifier
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState())
                    .padding(start = DK.gutter, end = DK.gutter, top = 4.dp, bottom = 24.dp),
                verticalArrangement = Arrangement.spacedBy(16.dp),
            ) {
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Header(current)
                    Tiles(busy = busy, launchable = launchable && idle) { run(it, null) }
                    val footer = when {
                        error != null -> error
                        !canWrite -> "只读模式：电脑端未允许远程写入"
                        current.request == null -> LaunchUnavailableError().message
                        else -> null
                    }
                    if (footer != null) {
                        Text(
                            footer, color = if (error != null) DK.colors.red else DK.colors.secondary,
                            style = IosText.footnote, modifier = Modifier.padding(horizontal = 4.dp),
                        )
                    }
                }
                if (current.localProjects.isNotEmpty()) {
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        Box(Modifier.fillMaxWidth().background(DK.card, DK.cardShape)) {
                            LaunchProjectPicker(current, projectId, { projectId = it }, enabled = idle)
                        }
                        Text(
                            "默认在工作空间上启动（与电脑端一致）；需要时可改到某个项目目录。",
                            color = DK.colors.secondary, style = IosText.footnote, modifier = Modifier.padding(horizontal = 4.dp),
                        )
                    }
                }
                if (live.isNotEmpty()) {
                    Group(header = { SectionLabel("正在运行", icon = Icons.Filled.Bolt, trailing = "${live.size}") }) {
                        live.forEachIndexed { index, card ->
                            if (index > 0) RowDivider()
                            RunningRow(card, previews[card.sessionId], enabled = idle) { onOpen(card) }
                        }
                    }
                }
                if (recent.isNotEmpty()) {
                    Group(header = { SectionLabel("最近启动 · 点按恢复", icon = Icons.Filled.History) }) {
                        recent.forEachIndexed { index, record ->
                            if (index > 0) RowDivider()
                            val tool = CliTool.of(record.cliTool) ?: CliTool.Claude
                            RecordRow(record, tool, enabled = launchable && idle) { run(tool, record.resumeSessionId) }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun Header(target: LaunchTarget) {
    val accent = MaterialTheme.colorScheme.primary
    Row(
        Modifier.padding(horizontal = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (target.project != null) {
            ProjectMonogram(target.title, size = 44.dp)
        } else {
            Box(
                Modifier.size(44.dp).background(accent.copy(alpha = 0.15f), RoundedCornerShape(10.dp)),
                contentAlignment = Alignment.Center,
            ) { Icon(Icons.Filled.Layers, contentDescription = null, tint = accent, modifier = Modifier.size(24.dp)) }
        }
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(target.title, style = IosText.title3.copy(fontWeight = FontWeight.Bold), maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(
                launchSubtitle(target), color = DK.colors.secondary, style = IosText.caption,
                maxLines = 1, overflow = TextOverflow.MiddleEllipsis,
            )
        }
    }
}

@Composable
private fun Tiles(busy: String?, launchable: Boolean, onRun: (CliTool) -> Unit) {
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        for (tool in CliTool.entries) {
            Column(
                Modifier
                    .weight(1f)
                    .alpha(if (launchable || busy != null) 1f else 0.5f)
                    .pressableCard(enabled = launchable) { onRun(tool) }
                    .background(DK.card, DK.cardShape)
                    .padding(vertical = 14.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (busy == tool.rawValue) {
                    Box(Modifier.size(40.dp), contentAlignment = Alignment.Center) {
                        CircularProgressIndicator(Modifier.size(24.dp), strokeWidth = 2.dp)
                    }
                } else {
                    CLIGlyph(if (tool == CliTool.None) null else tool.rawValue, size = 40.dp)
                }
                Text(
                    if (tool == CliTool.Claude) "Claude" else tool.label,
                    style = IosText.subheadline.copy(fontWeight = FontWeight.SemiBold), maxLines = 1,
                )
            }
        }
    }
}

@Composable
private fun Group(header: @Composable () -> Unit, content: @Composable () -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Box(Modifier.padding(horizontal = 4.dp)) { header() }
        Column(Modifier.fillMaxWidth().background(DK.card, DK.cardShape)) { content() }
    }
}

@Composable
private fun RowDivider() {
    HorizontalDivider(Modifier.padding(start = 58.dp), thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
}

@Composable
private fun RunningRow(card: MirrorCard, preview: String?, enabled: Boolean, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().clickable(enabled = enabled, onClick = onClick).padding(horizontal = 16.dp, vertical = 10.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        CLIGlyph(card.cliTool, size = 30.dp)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(
                card.displayTitle, style = IosText.subheadline.copy(fontWeight = FontWeight.SemiBold),
                maxLines = 1, overflow = TextOverflow.Ellipsis,
            )
            if (preview != null) {
                Text(preview, color = DK.colors.secondary, style = IosText.caption, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        PhaseCapsule(card.phase, text = card.chat?.capsuleText)
    }
}

@Composable
private fun RecordRow(record: LaunchRecord, tool: CliTool, enabled: Boolean, onClick: () -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .alpha(if (enabled) 1f else 0.5f)
            .clickable(enabled = enabled, onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 10.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        CLIGlyph(tool.rawValue, size = 30.dp)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(launchRecordTitle(record), style = IosText.subheadline, maxLines = 2, overflow = TextOverflow.Ellipsis)
            Text(launchRecordMeta(record), color = DK.colors.secondary, style = IosText.caption)
        }
        Spacer(Modifier.height(1.dp))
        Icon(Icons.Filled.Replay, contentDescription = "恢复", tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(22.dp))
    }
}

/** 最近启动行的标题：最后一句 prompt，否则「会话 abcd1234…」。 */
fun launchRecordTitle(record: LaunchRecord): String =
    nonEmpty(record.lastPrompt) ?: "会话 ${record.resumeSessionId.orEmpty().take(8)}…"

/** 最近启动行的元信息：「Claude · 3 分钟前」。 */
fun launchRecordMeta(record: LaunchRecord, now: java.time.Instant = java.time.Instant.now()): String {
    val tool = cliDisplayName(record.cliTool ?: "claude")
    val ago = record.launchedAt?.let(::parseLooseISO8601)?.let { shortRelative(it, now) }
    return listOfNotNull(tool, ago).joinToString(" · ")
}

/** 项目首字母方块：颜色由名称稳定散列（与 iOS 同一散列，同名项目两端同色）。 */
@Composable
fun ProjectMonogram(name: String, modifier: Modifier = Modifier, size: Dp = 34.dp) {
    val color = projectMonogramPalette(DK.colors)[projectMonogramIndex(name)]
    val letter = if (name.isEmpty()) "?" else String(Character.toChars(name.codePointAt(0))).uppercase()
    Box(
        modifier.size(size).background(color.copy(alpha = 0.15f), RoundedCornerShape(size * 0.28f)).clearAndSetSemantics {},
        contentAlignment = Alignment.Center,
    ) {
        Text(letter, color = color, style = TextStyle(fontSize = (size.value * 0.44f).sp, fontWeight = FontWeight.Bold))
    }
}

/** djb2（按 Unicode 标量，32 位回绕）对 10 色调色板取模。 */
fun projectMonogramIndex(name: String): Int {
    var hash = 5381u
    name.codePoints().forEach { hash = hash * 33u + it.toUInt() }
    return (hash % 10u).toInt()
}

private fun projectMonogramPalette(c: com.ccpanes.core.design.DKColors): List<Color> = listOf(
    c.blue, c.purple, Color(0xFFFF2D55), c.orange, c.teal, c.indigo, c.green, c.cyan, c.mint, Color(0xFFA2845E),
)
