package com.ccpanes.contacts

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.ChatBubble
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Checklist
import androidx.compose.material.icons.filled.DoNotTouch
import androidx.compose.material.icons.filled.GppMaybe
import androidx.compose.material.icons.filled.HelpCenter
import androidx.compose.material.icons.filled.PersonOff
import androidx.compose.material.icons.filled.RadioButtonUnchecked
import androidx.compose.material.icons.filled.VerifiedUser
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.CenterAlignedTopAppBar
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ccpanes.core.AcpEngineStyle
import com.ccpanes.core.abbreviatePath
import com.ccpanes.core.design.CLIGlyph
import com.ccpanes.core.design.DK
import com.ccpanes.core.design.DKColors
import com.ccpanes.core.design.PhaseCapsule
import com.ccpanes.core.design.PhaseDot
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.launch

/**
 * Bot 详情（整页，带标题栏）：所在电脑、引擎、工作目录、远程权限（§5.3 四级；`full` 红色警示 + 二次确认）。
 *
 * @param contactId `BotContact.id`（`电脑id/botId`）。
 * @param onMessage 点「发消息」。
 * @param onBack 非 null 时标题栏显示返回按钮。
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun BotDetailView(
    contactId: String,
    model: ContactsModel,
    onMessage: () -> Unit,
    modifier: Modifier = Modifier,
    onBack: (() -> Unit)? = null,
) {
    val contact = model.contact(contactId)
    Scaffold(
        modifier = modifier,
        containerColor = DK.canvas,
        topBar = {
            CenterAlignedTopAppBar(
                title = { Text(contact?.name ?: "Bot", maxLines = 1, overflow = TextOverflow.Ellipsis, fontSize = 17.sp, fontWeight = FontWeight.SemiBold) },
                navigationIcon = {
                    if (onBack != null) {
                        IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "返回") }
                    }
                },
                colors = TopAppBarDefaults.topAppBarColors(containerColor = DK.canvas, scrolledContainerColor = DK.canvas),
            )
        },
    ) { padding ->
        if (contact != null) {
            BotDetailContent(contact, model, onMessage, Modifier.padding(padding))
        } else {
            ContactsUnavailable(Icons.Filled.PersonOff, "找不到这个 Bot", modifier = Modifier.padding(padding))
        }
    }
}

/** Bot 详情正文（不带标题栏；`:app` 自己有外壳时用它）。 */
@Composable
fun BotDetailContent(contact: BotContact, model: ContactsModel, onMessage: () -> Unit, modifier: Modifier = Modifier) {
    val node = model.node(contact.nodeId)
    val online = model.isOnline(contact)
    val presence = BotPresence.of(contact, online)
    val canEdit = model.service.canEditPolicy
    val scope = rememberCoroutineScope()
    var pendingFull by remember { mutableStateOf(false) }
    var saving by remember { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf<String?>(null) }

    fun save(change: BotRemoteChange, marker: String? = null) {
        scope.launch {
            saving = marker ?: change.policy?.raw
            try {
                model.update(change, contact)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                error = e.message ?: e.toString()
            } finally {
                saving = null
            }
        }
    }

    Box(modifier.fillMaxSize(), contentAlignment = Alignment.TopCenter) {
        Column(
            Modifier
                .widthIn(max = READABLE_WIDTH)
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = DK.gutter, vertical = 12.dp),
        ) {
            // 头部
            Column(
                Modifier.fillMaxWidth().padding(vertical = 6.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                BotAvatar(contact, size = 76.dp, presence = presence)
                Text(contact.name, fontSize = 22.sp, fontWeight = FontWeight.Bold, textAlign = TextAlign.Center)
                contact.personaSummary?.let {
                    Text(it, fontSize = 15.sp, color = DK.colors.secondary, textAlign = TextAlign.Center)
                }
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                    PhaseCapsule(presence.phase, text = presence.label)
                    PolicyBadge(contact.remotePolicy, compact = false)
                }
                Button(
                    onClick = onMessage,
                    enabled = online,
                    modifier = Modifier.fillMaxWidth().padding(top = 4.dp),
                    contentPadding = PaddingValues(vertical = 14.dp),
                ) {
                    Icon(Icons.Filled.ChatBubble, contentDescription = null, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(8.dp))
                    Text("发消息", fontSize = 17.sp)
                }
            }

            GroupHeader("远程权限")
            GroupCard {
                if (contact.remotePolicy.isDangerous) FullPolicyWarning()
                RemotePolicy.levels.forEachIndexed { index, level ->
                    if (index > 0) RowDivider()
                    PolicyRow(
                        level = level,
                        selected = contact.remotePolicy == level,
                        saving = saving == level.raw,
                        enabled = canEdit && saving == null,
                    ) {
                        if (level.isDangerous) pendingFull = true else save(BotRemoteChange(policy = level))
                    }
                }
                if (contact.remotePolicy == RemotePolicy.Allowlist) {
                    RowDivider()
                    AllowKindsRow(contact, enabled = canEdit && saving == null) { kinds ->
                        save(BotRemoteChange(allowKinds = kinds), marker = "kinds")
                    }
                }
            }
            GroupFooter(policyFooter(canEdit))

            GroupHeader("信息")
            GroupCard {
                InfoRow("所在电脑") {
                    Box(Modifier.size(8.dp).background(if (online) DK.colors.green else DK.colors.gray, CircleShape))
                    Text(node?.name ?: "-", fontSize = 17.sp, color = DK.colors.secondary, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    if (node?.isCurrent == true) Text("当前", fontSize = 17.sp, color = MaterialTheme.colorScheme.primary)
                }
                val via = model.directories[contact.nodeId]?.via
                if (via != null && online) {
                    RowDivider()
                    InfoRow("线路") { Text(via.label, fontSize = 17.sp, color = DK.colors.secondary) }
                }
                RowDivider()
                InfoRow("引擎") {
                    CLIGlyph(contact.engineId, size = 22.dp)
                    Text(AcpEngineStyle.label(contact.engineId), fontSize = 17.sp, color = DK.colors.secondary)
                }
                // SharedBot 不含 cwd（§5.2）；旧 / 扩展字段带了才显示。
                contact.cwd?.let { cwd ->
                    RowDivider()
                    InfoRow("工作目录") {
                        SelectionContainer {
                            Text(
                                abbreviatePath(cwd), fontSize = 16.sp, fontFamily = FontFamily.Monospace,
                                color = DK.colors.secondary, maxLines = 2, overflow = TextOverflow.MiddleEllipsis,
                                textAlign = TextAlign.End,
                            )
                        }
                    }
                }
                RowDivider()
                InfoRow("Bot ID") {
                    SelectionContainer {
                        Text(
                            contact.botId, fontSize = 16.sp, fontFamily = FontFamily.Monospace,
                            color = DK.colors.secondary, textAlign = TextAlign.End,
                        )
                    }
                }
            }
            Spacer(Modifier.size(24.dp))
        }
    }

    if (pendingFull) {
        AlertDialog(
            onDismissRequest = { pendingFull = false },
            icon = { Icon(Icons.Filled.GppMaybe, contentDescription = null, tint = DK.colors.red) },
            title = { Text("开启「完全信任」？") },
            text = {
                Text("已配对设备发来的消息将在「${node?.name ?: "这台电脑"}」上全部自动放行——读写文件、执行命令都不再询问。只对你信任的设备开启。")
            },
            confirmButton = {
                TextButton(onClick = {
                    pendingFull = false
                    save(BotRemoteChange(policy = RemotePolicy.Full, confirmFull = true))
                }) { Text("开启完全信任", color = DK.colors.red, fontWeight = FontWeight.SemiBold) }
            },
            dismissButton = { TextButton(onClick = { pendingFull = false }) { Text("取消") } },
        )
    }
    error?.let { message ->
        AlertDialog(
            onDismissRequest = { error = null },
            title = { Text("修改失败") },
            text = { Text(message) },
            confirmButton = { TextButton(onClick = { error = null }) { Text("好") } },
        )
    }
}

private fun policyFooter(canEdit: Boolean): String {
    val base = "只作用于由其他设备消息开启的回合，不影响在电脑上手动发起的对话。要停止共享这个 Bot，请在电脑端「联系人 → 远程权限」关闭共享。"
    return if (canEdit) base else base + "\n请在该电脑 CC-Panes 的 Bot 设置里修改。"
}

@Composable
private fun PolicyRow(level: RemotePolicy, selected: Boolean, saving: Boolean, enabled: Boolean, onSelect: () -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .clickable(enabled = enabled, role = Role.RadioButton) { if (!selected) onSelect() }
            .semantics { this.selected = selected }
            .padding(horizontal = 16.dp, vertical = 11.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.Top,
    ) {
        Icon(level.icon, contentDescription = null, tint = PolicyBadge.tint(level, DK.colors), modifier = Modifier.width(24.dp))
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Text(
                level.label,
                fontSize = 17.sp,
                fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                color = if (level.isDangerous) DK.colors.red else MaterialTheme.colorScheme.onSurface,
            )
            Text(level.detail, fontSize = 12.sp, lineHeight = 16.sp, color = DK.colors.secondary)
        }
        when {
            saving -> CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
            selected -> Icon(Icons.Filled.Check, contentDescription = "已选", tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(20.dp))
        }
    }
}

/** allowlist：可勾选的工具类型（勾一个即 PATCH 一次 `remoteAllowKinds`）。 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun AllowKindsRow(contact: BotContact, enabled: Boolean, onChange: (List<String>) -> Unit) {
    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text("自动放行的工具类型", fontSize = 15.sp, fontWeight = FontWeight.SemiBold)
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            for (kind in RemotePolicy.allowKinds) {
                val on = kind.id in contact.remoteAllowKinds
                val content = if (on) Color.White else MaterialTheme.colorScheme.onSurface
                Row(
                    Modifier
                        .background(if (on) DK.colors.blue else DK.inset, CircleShape)
                        .clickable(enabled = enabled, role = Role.Checkbox) {
                            onChange(contact.remoteAllowKinds.filter { it != kind.id } + if (on) emptyList() else listOf(kind.id))
                        }
                        .semantics { selected = on }
                        .padding(horizontal = 10.dp, vertical = 6.dp),
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(
                        if (on) Icons.Filled.CheckCircle else Icons.Filled.RadioButtonUnchecked,
                        contentDescription = null, tint = content, modifier = Modifier.size(14.dp),
                    )
                    Text(kind.label, style = DK.caption, color = content)
                }
            }
        }
        if (contact.remoteAllowKinds.isEmpty()) {
            Text("还没勾选：等同逐条审批", fontSize = 12.sp, color = DK.colors.secondary)
        }
    }
}

/** `full` 常驻红色警示。 */
@Composable
fun FullPolicyWarning(modifier: Modifier = Modifier) {
    val red = DK.colors.red
    Row(
        modifier.fillMaxWidth().background(red.copy(alpha = 0.12f)).padding(horizontal = 16.dp, vertical = 11.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(Icons.Filled.GppMaybe, contentDescription = null, tint = red, modifier = Modifier.width(24.dp))
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text("最高权限已开启", fontSize = 15.sp, fontWeight = FontWeight.SemiBold, color = red)
            Text("其他设备触发的回合会自动执行任何工具，包括写文件与运行命令。", fontSize = 12.sp, lineHeight = 16.sp, color = red)
        }
    }
}

/** 远程策略图标（对应 iOS `RemotePolicy.symbol`）。 */
val RemotePolicy.icon: ImageVector
    get() = when (this) {
        RemotePolicy.Deny -> Icons.Filled.DoNotTouch
        RemotePolicy.AskOrigin -> Icons.Filled.VerifiedUser
        RemotePolicy.Allowlist -> Icons.Filled.Checklist
        RemotePolicy.Full -> Icons.Filled.GppMaybe
        is RemotePolicy.Unknown -> Icons.Filled.HelpCenter
    }

/** 远程策略徽标。行内（compact）只显示需要注意的两档：`full`（红）与 `deny`（灰）。 */
@Composable
fun PolicyBadge(policy: RemotePolicy, compact: Boolean, modifier: Modifier = Modifier) {
    if (compact && !policy.isDangerous && policy != RemotePolicy.Deny) return
    val tint = PolicyBadge.tint(policy, DK.colors)
    Row(
        modifier
            .background(tint.copy(alpha = 0.14f), CircleShape)
            .padding(horizontal = 6.dp, vertical = 2.dp)
            .semantics(mergeDescendants = true) { contentDescription = "远程权限：${policy.label}" },
        horizontalArrangement = Arrangement.spacedBy(3.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(policy.icon, contentDescription = null, tint = tint, modifier = Modifier.size(12.dp))
        if (!compact || policy.isDangerous) {
            Text(policy.label, fontSize = 11.sp, lineHeight = 13.sp, fontWeight = FontWeight.SemiBold, color = tint, maxLines = 1, softWrap = false)
        }
    }
}

/** [PolicyBadge] 的配色。 */
object PolicyBadge {
    fun tint(policy: RemotePolicy, colors: DKColors): Color = when (policy) {
        RemotePolicy.Full -> colors.red
        RemotePolicy.Allowlist -> colors.blue
        RemotePolicy.AskOrigin -> colors.green
        RemotePolicy.Deny, is RemotePolicy.Unknown -> colors.secondary
    }
}

/** Bot 头像：emoji 或名字首字，底色取 Bot 的 `color`（无则按 id 稳定取色），右下角在线点。 */
@Composable
fun BotAvatar(contact: BotContact, modifier: Modifier = Modifier, size: Dp = 44.dp, presence: BotPresence? = null) {
    val tint = botTint(contact, DK.colors)
    val fontSize = with(LocalDensity.current) { (size * if (contact.avatarIsEmoji) 0.5f else 0.42f).toSp() }
    Box(modifier.size(size).clearAndSetSemantics {}) {
        Box(Modifier.fillMaxSize().background(tint.copy(alpha = 0.18f), CircleShape), contentAlignment = Alignment.Center) {
            Text(
                contact.avatarText,
                fontSize = fontSize,
                fontWeight = FontWeight.SemiBold,
                color = if (contact.avatarIsEmoji) MaterialTheme.colorScheme.onSurface else tint,
                maxLines = 1,
                softWrap = false,
            )
        }
        if (presence != null) {
            Box(Modifier.align(Alignment.BottomEnd).offset(2.dp, 2.dp).background(DK.card, CircleShape).padding(2.dp)) {
                PhaseDot(presence.phase, size = maxOf(9.dp, size * 0.22f))
            }
        }
    }
}

private fun botTint(contact: BotContact, colors: DKColors): Color {
    contact.color?.let(BotAvatarStyle::parseCssColor)?.let { return Color(0xFF000000 or it.toLong()) }
    val palette = listOf(
        colors.orange, colors.teal, colors.indigo, Color(0xFFFF2D55), colors.blue, colors.purple, colors.mint, Color(0xFFA2845E),
    )
    return palette[BotAvatarStyle.paletteIndex(contact.botId, palette.size)]
}

// region 分组列表积木（对应 iOS insetGrouped：小标题 + 圆角卡 + 行间分隔线）

internal val READABLE_WIDTH = 640.dp

@Composable
internal fun GroupHeader(title: String, modifier: Modifier = Modifier) {
    Text(
        title, fontSize = 13.sp, color = DK.colors.secondary,
        modifier = modifier.padding(start = 16.dp, end = 16.dp, top = 18.dp, bottom = 6.dp),
    )
}

@Composable
internal fun GroupFooter(text: String, modifier: Modifier = Modifier) {
    Text(
        text, fontSize = 13.sp, lineHeight = 18.sp, color = DK.colors.secondary,
        modifier = modifier.padding(start = 16.dp, end = 16.dp, top = 6.dp),
    )
}

@Composable
internal fun GroupCard(modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    Column(modifier.fillMaxWidth().clip(DK.cardShape).background(DK.card), content = content)
}

@Composable
internal fun RowDivider() {
    HorizontalDivider(Modifier.padding(start = 16.dp), thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
}

@Composable
private fun InfoRow(label: String, value: @Composable () -> Unit) {
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 11.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, fontSize = 17.sp)
        Row(
            Modifier.weight(1f),
            horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.End),
            verticalAlignment = Alignment.CenterVertically,
        ) { value() }
    }
}

/** 空状态（对应 iOS `ContentUnavailableView`）。 */
@Composable
internal fun ContactsUnavailable(icon: ImageVector, title: String, modifier: Modifier = Modifier, description: String? = null) {
    Column(
        modifier.fillMaxSize().padding(32.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterVertically),
    ) {
        Icon(icon, contentDescription = null, tint = DK.colors.secondary, modifier = Modifier.size(48.dp).alpha(0.8f))
        Text(title, fontSize = 22.sp, fontWeight = FontWeight.Bold, textAlign = TextAlign.Center)
        if (description != null) Text(description, fontSize = 15.sp, color = DK.colors.secondary, textAlign = TextAlign.Center)
    }
}

// endregion
