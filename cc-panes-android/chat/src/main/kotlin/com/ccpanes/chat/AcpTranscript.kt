package com.ccpanes.chat

import kotlinx.serialization.json.JsonElement

/** 对话条目的内容变体。 */
sealed interface ChatItemKind {
    data class User(val text: String) : ChatItemKind
    data class Assistant(val text: String) : ChatItemKind

    /** done：思考流已被后续条目或回合结束收口。 */
    data class Thought(val text: String, val done: Boolean) : ChatItemKind
    data class ToolCall(val call: AcpToolCall) : ChatItemKind
    data class Plan(val entries: List<AcpPlanEntry>) : ChatItemKind
    data class Image(val mimeType: String) : ChatItemKind
    data class Notice(val text: String) : ChatItemKind
}

/** 对话流中的一条渲染条目。id 在条目生命期内稳定（流式续写不换 id）。 */
data class ChatItem(
    val id: String,
    val kind: ChatItemKind,
    /** 子 agent 归属（claude-agent-acp `_meta.claudeCode.parentToolUseId`）。 */
    val parentToolCallId: String? = null,
    /** 本地乐观插入的用户消息：等待服务端 user_message_chunk 回显时要吞掉的剩余文本。 */
    val echoRemaining: String? = null,
    /** 用户消息的 promptId（本机发送时生成；远端来的取自 `user_prompt`）。 */
    val promptId: String? = null,
    /** 发起方（`user_prompt.origin`）；本机发送为 "mobile"。 */
    val origin: String? = null,
    /** 本机发送、尚未收到服务端 `user_prompt` 确认。 */
    val promptPending: Boolean = false,
    /** 本机发送失败（POST 报错）的原因；非 null 时气泡标「发送失败」而不是一直「发送中」。 */
    val promptError: String? = null,
    /** 用户消息附带的图片（`User` 条目）；历史重放里图片字节被省略时为占位。 */
    val images: List<ChatImage> = emptyList(),
)

data class PermissionOption(val optionId: String, val name: String, val kind: String) {
    val id: String get() = optionId
    val isAllow: Boolean get() = kind.startsWith("allow")
}

/** `permission_request` 待处理审批。 */
data class PendingPermission(
    val requestKey: String,
    val title: String,
    val toolKind: String?,
    val toolCallId: String?,
    val detail: String?,
    val options: List<PermissionOption>,
    val responding: Boolean = false,
    val error: String? = null,
) {
    val id: String get() = requestKey

    companion object {
        fun parse(requestKey: String, params: JsonElement?): PendingPermission {
            val call = params["toolCall"]
            return PendingPermission(
                requestKey = requestKey,
                title = call["title"].string ?: "工具调用请求授权",
                toolKind = call["kind"].string,
                toolCallId = call["toolCallId"].string,
                detail = detail(call),
                options = (params["options"].array ?: emptyList()).mapNotNull { o ->
                    val id = o["optionId"].string ?: return@mapNotNull null
                    PermissionOption(optionId = id, name = o["name"].string ?: id, kind = o["kind"].string ?: "")
                },
            )
        }

        /** 卡片副标题：rawInput.command / path，其次 locations。 */
        private fun detail(call: JsonElement?): String? {
            val input = call["rawInput"]
            for (key in listOf("command", "cmd", "file_path", "path", "url")) {
                input[key].string?.let { return it }
                input[key].array?.let { parts -> return parts.mapNotNull { it.string }.joinToString(" ") }
            }
            return call["locations"].array?.firstOrNull()["path"].string
        }
    }
}

/** `elicitation_request` 待回答的提问。 */
data class PendingQuestion(
    val requestKey: String,
    val message: String,
    val form: QuestionForm,
    val responding: Boolean = false,
    val error: String? = null,
) {
    val id: String get() = requestKey

    companion object {
        fun parse(requestKey: String, params: JsonElement?): PendingQuestion = PendingQuestion(
            requestKey = requestKey,
            message = params["message"].string ?: "",
            form = QuestionForm.parse(mode = params["mode"].string, schema = params["requestedSchema"]),
        )
    }
}

/** 底部停靠卡：同一时刻只显示一张（先审批后提问，按到达顺序）。 */
sealed interface DockedCard {
    data class Permission(val request: PendingPermission) : DockedCard
    data class Question(val question: PendingQuestion) : DockedCard
}

data class AcpUsage(val used: Int, val size: Int) {
    val fraction: Double get() = if (size > 0) minOf(1.0, used.toDouble() / size.toDouble()) else 0.0
}
