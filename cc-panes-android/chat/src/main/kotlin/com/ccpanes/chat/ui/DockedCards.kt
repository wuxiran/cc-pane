package com.ccpanes.chat.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowForward
import androidx.compose.material.icons.automirrored.filled.HelpOutline
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.VerifiedUser
import androidx.compose.material3.Icon
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ccpanes.chat.AcpToolCall
import com.ccpanes.chat.PendingPermission
import com.ccpanes.chat.PendingQuestion
import com.ccpanes.chat.PermissionOption
import com.ccpanes.chat.QuestionForm
import com.ccpanes.chat.bool
import com.ccpanes.chat.array
import com.ccpanes.chat.jsonOf
import com.ccpanes.chat.string
import com.ccpanes.core.BuildTarget
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

/**
 * 停靠在输入框上方的审批卡（桌面 PermissionCard）：warning 10% 底 + 30% 描边、圆角 12；
 * 选项全部来自服务端 payload（optionId/name/kind）：allow → success 色、reject → danger 色、其余中性。
 *
 * @param queued 后面还排着几项（审批 + 提问）。
 * @param onRespond 选中的 optionId；null = 取消请求。
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun PermissionCard(
    request: PendingPermission,
    queued: Int,
    readOnly: Boolean,
    modifier: Modifier = Modifier,
    onRespond: (String?) -> Unit,
) {
    val shape = RoundedCornerShape(12.dp)
    val meta = listOfNotNull(request.toolKind?.let(AcpToolCall::kindLabel), if (queued > 0) "还有 $queued 项排队" else null)
        .takeIf { it.isNotEmpty() }?.joinToString(" · ")
    Column(
        modifier
            .fillMaxWidth()
            .shadow(2.dp, shape)
            .background(CT.content, shape)
            .background(CT.statusBg(CT.warning), shape)
            .chatBorder(CT.statusBorder(CT.warning), 12.dp)
            .padding(horizontal = 14.dp, vertical = 10.dp),
    ) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(Icons.Filled.VerifiedUser, contentDescription = null, tint = CT.warning, modifier = Modifier.size(15.dp))
            Text("权限请求", style = CT.font(CT.small, FontWeight.Medium), color = CT.warning)
            if (meta != null) Text(meta, style = CT.font(CT.caption), color = CT.textTertiary)
        }
        Text(request.title, style = CT.font(CT.small), color = CT.textPrimary, modifier = Modifier.padding(top = 4.dp))
        request.detail?.let { detail ->
            Text(
                detail, style = CT.mono(CT.caption), color = CT.textSecondary, maxLines = 3, overflow = TextOverflow.MiddleEllipsis,
                modifier = Modifier
                    .padding(top = 6.dp)
                    .fillMaxWidth()
                    .background(CT.hover, RoundedCornerShape(4.dp))
                    .padding(horizontal = 8.dp, vertical = 4.dp),
            )
        }
        request.error?.let { Text(it, style = CT.font(CT.small), color = CT.danger, modifier = Modifier.padding(top = 4.dp)) }
        Box(Modifier.padding(top = 8.dp)) {
            when {
                readOnly -> Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                    Icon(Icons.Filled.Lock, contentDescription = null, tint = CT.textTertiary, modifier = Modifier.size(13.dp))
                    Text("远程只读模式，请在电脑端处理", style = CT.font(CT.small), color = CT.textTertiary)
                }
                request.options.isEmpty() -> PermissionOptionButton("取消请求", tone = null, enabled = true) { onRespond(null) }
                else -> Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (request.responding) ChatSpinner(size = 16.dp)
                    FlowRow(
                        Modifier.alpha(if (request.responding) 0.5f else 1f),
                        horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        for (option in request.options) {
                            PermissionOptionButton(option.name, tone = optionTone(option), enabled = !request.responding) {
                                onRespond(option.optionId)
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun optionTone(option: PermissionOption): Color? = when {
    option.kind.startsWith("allow") -> CT.success
    option.kind.startsWith("reject") -> CT.danger
    else -> null
}

@Composable
private fun PermissionOptionButton(title: String, tone: Color?, enabled: Boolean, onClick: () -> Unit) {
    val shape = RoundedCornerShape(6.dp)
    Box(
        Modifier
            .heightIn(min = 36.dp)
            .clip(shape)
            .background(tone?.let(CT::statusBg) ?: Color.Transparent)
            .chatBorder(tone?.let(CT::statusBorder) ?: CT.border, 6.dp)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .padding(horizontal = 14.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(title, style = CT.font(CT.small), color = tone ?: CT.textPrimary, maxLines = 1)
    }
}

/**
 * 停靠的提问卡（桌面 QuestionCard：overlay 底、圆角 16；选项行带序号方块；「跳过」+「发送」胶囊）。
 * 看不懂的 schema 只给「跳过 / 取消」。
 *
 * @param onRespond ACP elicitation 响应：`{action: accept, content}` / `{action: decline}` / `{action: cancel}`。
 */
@Composable
fun QuestionCardView(
    request: PendingQuestion,
    readOnly: Boolean,
    modifier: Modifier = Modifier,
    onRespond: (JsonElement) -> Unit,
) {
    var draft by remember(request.requestKey) { mutableStateOf(emptyMap<String, JsonElement>()) }
    val content = request.form.content(draft)
    val sendDisabled = request.form.unsupported || content == null
    val locked = request.responding || readOnly
    val shape = RoundedCornerShape(16.dp)
    Column(
        modifier
            .fillMaxWidth()
            .shadow(2.dp, shape)
            .background(CT.overlay, shape)
            .chatBorder(CT.border, 16.dp)
            .padding(horizontal = 16.dp, vertical = 12.dp),
    ) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(Icons.AutoMirrored.Filled.HelpOutline, contentDescription = null, tint = CT.textSecondary, modifier = Modifier.size(15.dp))
            Text("Agent 提问", style = CT.font(CT.small, FontWeight.Medium), color = CT.textSecondary)
            Spacer(Modifier.weight(1f))
            Box(
                Modifier.size(32.dp).clip(CircleShape).clickable(enabled = !locked, role = Role.Button) {
                    onRespond(jsonOf(mapOf("action" to "cancel")))
                },
                contentAlignment = Alignment.Center,
            ) {
                Icon(Icons.Filled.Close, contentDescription = "关闭提问", tint = CT.textSecondary, modifier = Modifier.size(14.dp))
            }
        }
        if (request.message.isNotEmpty()) {
            Text(request.message, fontSize = 14.sp, color = CT.textPrimary, modifier = Modifier.padding(top = 10.dp))
        }
        if (request.form.fields.isNotEmpty()) {
            Column(
                Modifier.padding(top = 10.dp).heightIn(max = 280.dp).verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(16.dp),
            ) {
                for (field in request.form.fields) {
                    QuestionFieldView(field, value = draft[field.id], enabled = !locked) { value ->
                        draft = if (value == null) draft - field.id else draft + (field.id to value)
                    }
                }
            }
        }
        if (request.form.unsupported) {
            Text(
                "部分问题${BuildTarget.deviceNoun}端暂不支持，请到电脑端回答或跳过",
                style = CT.font(CT.small), color = CT.warning, modifier = Modifier.padding(top = 8.dp),
            )
        }
        request.error?.let { Text(it, style = CT.font(CT.small), color = CT.danger, modifier = Modifier.padding(top = 8.dp)) }
        Row(
            Modifier.padding(top = 12.dp).fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End), verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(
                Modifier
                    .heightIn(min = 36.dp)
                    .clip(CircleShape)
                    .chatBorder(CT.border, 18.dp)
                    .clickable(enabled = !locked, role = Role.Button) { onRespond(jsonOf(mapOf("action" to "decline"))) }
                    .padding(horizontal = 14.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text("跳过", fontSize = 14.sp, color = CT.textPrimary)
            }
            Box(
                Modifier
                    .heightIn(min = 36.dp)
                    .alpha(if (sendDisabled) 0.4f else 1f)
                    .clip(CircleShape)
                    .background(CT.accent)
                    .clickable(enabled = !locked && !sendDisabled, role = Role.Button) {
                        if (content != null) {
                            onRespond(JsonObject(mapOf("action" to JsonPrimitive("accept"), "content" to JsonObject(content))))
                        }
                    }
                    .padding(horizontal = 18.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(if (request.responding) "发送中…" else "发送", fontSize = 14.sp, fontWeight = FontWeight.Medium, color = CT.content)
            }
        }
    }
}

/** 提问表单的一个字段：单选 / 多选（带序号方块）、开关、文本 / 数字输入。 */
@Composable
fun QuestionFieldView(
    field: QuestionForm.Field,
    value: JsonElement?,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    onValueChange: (JsonElement?) -> Unit,
) {
    Column(modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(field.title, fontSize = 14.sp, fontWeight = FontWeight.Medium, color = CT.textPrimary)
            if (!field.required) Text("可选", style = CT.font(CT.small), color = CT.textSecondary)
        }
        field.description?.let { Text(it, style = CT.font(CT.small), color = CT.textSecondary) }
        val multi = field.type == QuestionForm.FieldType.Multi
        when {
            field.choices.isNotEmpty() -> Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                field.choices.forEachIndexed { index, choice ->
                    val picked = value.array?.contains(JsonPrimitive(choice.value)) ?: (value.string == choice.value)
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .clip(RoundedCornerShape(12.dp))
                            .background(if (picked) CT.activeBg else Color.Transparent)
                            .clickable(enabled = enabled, role = if (multi) Role.Checkbox else Role.RadioButton) {
                                if (!multi) {
                                    onValueChange(JsonPrimitive(choice.value))
                                } else {
                                    val item = JsonPrimitive(choice.value)
                                    val list = value.array ?: emptyList()
                                    onValueChange(JsonArray(if (item in list) list - item else list + item))
                                }
                            }
                            .semantics { selected = picked }
                            .padding(horizontal = 12.dp, vertical = 8.dp),
                        horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Box(Modifier.size(28.dp).chatBorder(CT.border, 8.dp), contentAlignment = Alignment.Center) {
                            if (picked && multi) {
                                Icon(Icons.Filled.Check, contentDescription = null, tint = CT.textSecondary, modifier = Modifier.size(14.dp))
                            } else {
                                Text("${index + 1}", style = CT.font(CT.small), color = CT.textSecondary)
                            }
                        }
                        Text(choice.title, fontSize = 14.sp, color = CT.textPrimary, modifier = Modifier.weight(1f))
                        if (picked) {
                            Icon(
                                Icons.AutoMirrored.Filled.ArrowForward, contentDescription = null, tint = CT.textSecondary,
                                modifier = Modifier.size(14.dp),
                            )
                        }
                    }
                }
            }
            field.type == QuestionForm.FieldType.Bool -> Switch(
                checked = value.bool ?: false,
                onCheckedChange = { onValueChange(JsonPrimitive(it)) },
                enabled = enabled,
                colors = SwitchDefaults.colors(checkedTrackColor = CT.accent),
            )
            else -> {
                val text = value.string ?: ""
                BasicTextField(
                    value = text,
                    onValueChange = { onValueChange(JsonPrimitive(it)) },
                    enabled = enabled,
                    textStyle = TextStyle(fontSize = 14.sp, color = CT.textPrimary),
                    cursorBrush = SolidColor(CT.accent),
                    keyboardOptions = KeyboardOptions(
                        keyboardType = if (field.type == QuestionForm.FieldType.Text) KeyboardType.Text else KeyboardType.Decimal,
                    ),
                    modifier = Modifier.fillMaxWidth().chatBorder(CT.border, 12.dp).padding(horizontal = 12.dp, vertical = 10.dp),
                    decorationBox = { inner ->
                        Box {
                            if (text.isEmpty()) Text("输入回答", fontSize = 14.sp, color = CT.textTertiary)
                            inner()
                        }
                    },
                )
            }
        }
    }
}
