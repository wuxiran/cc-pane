package com.ccpanes.chat.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.SwapHoriz
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import com.ccpanes.chat.AcpChatSession
import com.ccpanes.chat.ChatHandoff
import com.ccpanes.chat.ChatHandoffBanner
import com.ccpanes.chat.ChatHandoffResult
import com.ccpanes.chat.ChatHeaderStatus
import com.ccpanes.chat.PendingHandoff
import com.ccpanes.core.AcpEngineInfo
import com.ccpanes.core.AcpEngineStyle
import com.ccpanes.core.design.CLIGlyph
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.launch

/**
 * 会话栏左侧的引擎身份区兼「切换引擎」入口（桌面 ChatEngineSwitch）：点开列出电脑端可用的其他
 * ACP 引擎，选中即自动做上下文交接（[AcpChatSession.switchEngine]）。生成中 / 有待处理请求 / 只读时
 * 只显示身份不可点。
 *
 * @param title 当前对话标题（新对话横幅「回到原对话」用）。
 * @param onSwitched 换引擎成功：由页面打开新对话。
 */
@Composable
fun ChatEngineSwitcher(
    session: AcpChatSession,
    title: String,
    engineId: String,
    cwd: String?,
    status: ChatHeaderStatus,
    modifier: Modifier = Modifier,
    narrow: Boolean = false,
    onSwitched: (AcpEngineInfo, ChatHandoffResult) -> Unit,
) {
    val scope = rememberCoroutineScope()
    var open by remember { mutableStateOf(false) }
    var engines by remember { mutableStateOf<List<AcpEngineInfo>?>(null) }
    val canSwitch = session.canSwitchEngine
    // 每次打开都重读：电脑上刚装好 / 登录的引擎要能马上出现
    LaunchedEffect(open) {
        if (open) {
            engines = try {
                session.engines()
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                emptyList()
            }
        }
    }
    Box(modifier) {
        Row(
            Modifier
                .clip(RoundedCornerShape(8.dp))
                .clickable(remember { MutableInteractionSource() }, indication = null, enabled = canSwitch, role = Role.DropdownList) {
                    open = true
                }
                .semantics {
                    contentDescription = "切换引擎，当前 ${AcpEngineStyle.label(engineId, engines ?: emptyList())}"
                    stateDescription = if (canSwitch) "换到另一个引擎继续本对话，会带上之前的上下文" else "生成中或有待处理的请求时不能切换"
                }
                .padding(vertical = 6.dp),
            horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically,
        ) {
            ChatSessionHeaderIdentity(engineId, cwd, status, narrow = narrow, engines = engines ?: emptyList())
            if (session.switchingEngine) {
                ChatSpinner()
            } else if (canSwitch) {
                Icon(Icons.Filled.KeyboardArrowDown, contentDescription = null, tint = CT.textTertiary, modifier = Modifier.size(14.dp))
            }
        }
        ChatPopover(open, { open = false }, width = 240.dp) {
            Text(
                "换到另一个引擎继续本对话（上下文交接）", style = CT.font(CT.caption), color = CT.textTertiary,
                modifier = Modifier.padding(horizontal = 8.dp, vertical = 6.dp),
            )
            val list = engines
            if (list == null) {
                Row(Modifier.padding(8.dp), horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                    ChatSpinner(size = 16.dp)
                    Text("正在读取引擎列表…", style = CT.font(CT.small), color = CT.textTertiary)
                }
            } else {
                val targets = ChatHandoff.targets(list, current = engineId)
                if (targets.isEmpty()) ChatPopoverRow(title = "没有其他可用引擎", disabled = true) {}
                for (engine in targets) {
                    ChatPopoverRow(title = engine.label, icon = CLIGlyph.engineIcon(engine.id)) {
                        open = false
                        scope.launch {
                            session.switchEngine(engine, sourceTitle = title)?.let { onSwitched(engine, it) }
                        }
                    }
                }
            }
        }
    }
}

/** 换引擎后新对话底部的提示条：说明下一条消息会带上之前的上下文，可回到原对话或不带上下文。 */
@Composable
fun ChatHandoffBannerView(handoff: PendingHandoff, modifier: Modifier = Modifier, onBack: () -> Unit, onDismiss: () -> Unit) {
    Row(
        modifier
            .fillMaxWidth()
            .background(CT.accent.copy(alpha = 0.08f), RoundedCornerShape(10.dp))
            .padding(start = 10.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(Icons.Filled.SwapHoriz, contentDescription = null, tint = CT.accent, modifier = Modifier.size(14.dp))
        Text(ChatHandoffBanner.message(handoff), style = CT.font(CT.small), color = CT.textSecondary, modifier = Modifier.weight(1f))
        Text(
            "回到原对话", style = CT.font(CT.small, FontWeight.Medium), color = CT.accent,
            modifier = Modifier.clip(RoundedCornerShape(6.dp)).clickable(role = Role.Button, onClick = onBack).padding(6.dp),
        )
        Box(
            Modifier.size(28.dp).clip(CircleShape).clickable(role = Role.Button, onClick = onDismiss),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                Icons.Filled.Close, contentDescription = if (handoff.context == null) "关闭提示" else "不带上下文",
                tint = CT.textTertiary, modifier = Modifier.size(12.dp),
            )
        }
    }
}
