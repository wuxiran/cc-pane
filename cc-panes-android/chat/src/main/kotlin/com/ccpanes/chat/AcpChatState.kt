package com.ccpanes.chat

import com.ccpanes.core.AcpChatPhase
import kotlinx.serialization.json.JsonElement

/**
 * 纯 reducer：事件环（WS 帧）→ 对话条目 + 审批/提问队列 + 快照。
 * 与桌面 useAgentChatStore / agentChatEvents.ts 同语义；无 IO、无时间依赖，可单测。
 *
 * iOS 版是值类型（`mutating func`）；这里是可变类 + [copy]：[AcpChatSession] 每次合批先 `copy()`、
 * 改完再整体换上，已发布给界面的实例不再被改动（Compose 按引用变化重组）。
 */
class AcpChatState(var snapshot: AcpChatSnapshot? = null) {
    private val _items = mutableListOf<ChatItem>()
    private val _pendingPermissions = mutableListOf<PendingPermission>()
    private val _pendingQuestions = mutableListOf<PendingQuestion>()
    private val _terminals = mutableMapOf<String, AcpTerminalOutput>()

    val items: List<ChatItem> get() = _items
    val pendingPermissions: List<PendingPermission> get() = _pendingPermissions
    val pendingQuestions: List<PendingQuestion> get() = _pendingQuestions
    val terminals: Map<String, AcpTerminalOutput> get() = _terminals

    /** 已应用的最大 seq（续传用 afterSeq）。 */
    var lastSeq = 0
        private set

    /** 收到 `synchronized` 后为 true：补发完毕、之后均为实时。 */
    var synchronized = false
        private set
    var availableCommands: List<String> = emptyList()
        private set
    var usage: AcpUsage? = null
        private set

    /** 当前回合（generating 期间）是否在跑；由 state / turn_ended 驱动。 */
    val phase: AcpChatPhase get() = snapshot?.phase ?: AcpChatPhase.Other("")

    /** session/load 历史回放暂存：commit 才替换正文，abort 丢弃。 */
    class Replay(val acpSessionId: String, val prefixLength: Int, val items: MutableList<ChatItem> = mutableListOf())

    var replay: Replay? = null
        private set

    private var nextId = 0

    /** 当前停靠卡：审批优先，同一时刻只一张。 */
    val dockedCard: DockedCard?
        get() = _pendingPermissions.firstOrNull()?.let(DockedCard::Permission)
            ?: _pendingQuestions.firstOrNull()?.let(DockedCard::Question)

    /** 独立副本（条目本身不可变，共享即可）。 */
    fun copy(): AcpChatState {
        val out = AcpChatState(snapshot)
        out._items += _items
        out._pendingPermissions += _pendingPermissions
        out._pendingQuestions += _pendingQuestions
        out._terminals += _terminals
        out.lastSeq = lastSeq
        out.synchronized = synchronized
        out.availableCommands = availableCommands
        out.usage = usage
        out.replay = replay?.let { Replay(it.acpSessionId, it.prefixLength, it.items.toMutableList()) }
        out.nextId = nextId
        return out
    }

    // region Frames

    /** 应用一帧。返回 false = 重复帧（seq 已应用）被丢弃。 */
    fun apply(frame: AcpFrame): Boolean = when (frame) {
        is AcpFrame.Event -> apply(frame.event)
        is AcpFrame.Reset -> {
            reset(frame.snapshot, frame.floorSeq)
            true
        }
        is AcpFrame.Synchronized -> {
            synchronized = true
            lastSeq = maxOf(lastSeq, frame.lastSeq)
            true
        }
        is AcpFrame.Closed -> {
            synchronized = false
            true
        }
    }

    /** 应用一条事件；seq ≤ lastSeq 的重复帧丢弃（服务端补发与实时流交界处可能重叠）。 */
    fun apply(event: AcpEvent): Boolean {
        if (event.seq <= lastSeq) return false
        lastSeq = event.seq
        dispatch(event.kind, event.payload)
        return true
    }

    /**
     * `reset`：afterSeq 已被裁剪 → 清空正文，套用快照，从 floorSeq 起重放。
     * floorSeq = 环内保留的最小 seq（§3.2），故 lastSeq 置 floorSeq-1，floorSeq 那条照常应用。
     */
    fun reset(snapshot: JsonElement, floorSeq: Int) {
        _items.clear()
        _pendingPermissions.clear()
        _pendingQuestions.clear()
        _terminals.clear()
        replay = null
        synchronized = false
        if (snapshot.obj != null) this.snapshot = AcpChatSnapshot(snapshot)
        lastSeq = maxOf(0, floorSeq - 1)
        this.snapshot?.error?.let { push(ChatItemKind.Notice(it)) }
    }

    /**
     * 本地乐观插入用户消息（发送时调用）。服务端的 `user_prompt`（同 promptId）只做确认不重复插入；
     * 适配器若再回显 user_message_chunk 也会被 echoRemaining 吞掉。
     */
    fun addLocalUser(text: String, promptId: String? = null, images: List<ChatImage> = emptyList()) {
        closeOpenThought()
        _items += ChatItem(
            id = makeId(), kind = ChatItemKind.User(text), echoRemaining = text, promptId = promptId,
            origin = "mobile", promptPending = promptId != null, images = images,
        )
    }

    /** 本机发送的 POST 失败：对应气泡停止「发送中」，改标失败原因（草稿仍留在输入框供重发）。 */
    fun markPromptFailed(promptId: String, error: String) {
        val i = _items.indexOfLast { it.promptId == promptId }
        if (i < 0 || !_items[i].promptPending) return
        _items[i] = _items[i].copy(promptPending = false, promptError = error)
    }

    /** `user_prompt {promptId, blocks, origin}`：任一入口发出的用户消息。 */
    private fun applyUserPrompt(payload: JsonElement) {
        val promptId = payload["promptId"].string
        val allBlocks = payload["blocks"].array ?: emptyList()
        // 换引擎后的首条消息带一块交接上下文：不当用户正文显示，改成用户气泡前的一条提示。
        val blocks = allBlocks.filter { !ChatHandoff.isContext(it["text"].string ?: "") }
        val carriesContext = blocks.size < allBlocks.size
        val notice = ChatItemKind.Notice(HANDOFF_NOTICE)
        if (promptId != null) {
            val i = _items.indexOfLast { it.promptId == promptId }
            if (i >= 0) {
                _items[i] = _items[i].copy(promptPending = false)
                if (carriesContext && (i == 0 || _items[i - 1].kind != notice)) {
                    _items.add(i, ChatItem(id = makeId(), kind = notice))
                }
                return
            }
        }
        if (carriesContext) push(notice)
        // 图片块单独收进 images（历史里字节被省略的也保留占位），不再降级成「[image]」文本
        val images = blocks.mapNotNull(ChatImage::fromBlock)
        val text = blocks.filter { it["type"].string != "image" }.joinToString("") { contentText(it) }
        if (text.isEmpty() && images.isEmpty()) return
        closeOpenThought()
        // echoRemaining：同一 prompt 若再经 user_message_chunk 回显，按文本吞掉不重复。
        content += ChatItem(
            id = makeId(), kind = ChatItemKind.User(text), echoRemaining = if (replay == null) text else null,
            promptId = promptId, origin = payload["origin"].string, images = images,
        )
    }

    fun pushNotice(text: String) = push(ChatItemKind.Notice(text))

    // endregion

    // region Dispatch

    private fun dispatch(kind: String, payload: JsonElement) {
        when (kind) {
            "update" -> applyUpdate(payload)
            "state" -> applyState(payload)
            "permission_request" -> {
                val key = payload["requestKey"].string ?: return
                val request = PendingPermission.parse(key, payload["params"])
                val i = _pendingPermissions.indexOfFirst { it.requestKey == key }
                if (i >= 0) _pendingPermissions[i] = request else _pendingPermissions += request
            }
            "user_prompt" -> applyUserPrompt(payload)
            "permission_resolved" -> {
                val key = payload["requestKey"].string ?: return
                // 别处（电脑 / 其他设备）先处理了：收卡并留一条可见记录。本机正在回复的不提示。
                val card = _pendingPermissions.firstOrNull { it.requestKey == key }
                if (card != null && !card.responding) {
                    val verdict = if (payload["optionId"].string == null) "取消" else "处理"
                    push(ChatItemKind.Notice("「${card.title}」已在${AcpOrigin.label(payload["by"].string)}端$verdict"))
                }
                resolvePermission(key)
            }
            "elicitation_request" -> {
                val key = payload["requestKey"].string ?: return
                if (_pendingQuestions.any { it.requestKey == key }) return
                _pendingQuestions += PendingQuestion.parse(key, payload["params"])
            }
            "elicitation_cancelled", "elicitation_resolved" -> payload["requestKey"].string?.let(::resolveQuestion)
            "turn_ended" -> applyTurnEnded(payload)
            "history_replay" -> applyHistoryReplay(payload)
            "terminal_output" -> applyTerminalOutput(payload)
            "notification" -> applyNotification(payload)
            "protocol_noise" -> Unit // 适配器杂音，桌面同样不进消息流
            // Bot 外部来源（IM / 组网）的投递公告；同一条消息另有 user_prompt（同 promptId）负责上屏。
            "external_prompt" -> Unit
            else -> pushOnce("[ACP] 未处理的事件类型: $kind")
        }
    }

    fun resolvePermission(key: String) {
        _pendingPermissions.removeAll { it.requestKey == key }
    }

    fun resolveQuestion(key: String) {
        _pendingQuestions.removeAll { it.requestKey == key }
    }

    /** 改一张审批卡（本机回复中 / 回复失败）；key 不存在时不动。 */
    fun updatePermission(key: String, transform: (PendingPermission) -> PendingPermission) {
        val i = _pendingPermissions.indexOfFirst { it.requestKey == key }
        if (i >= 0) _pendingPermissions[i] = transform(_pendingPermissions[i])
    }

    /** 改一张提问卡；key 不存在时不动。 */
    fun updateQuestion(key: String, transform: (PendingQuestion) -> PendingQuestion) {
        val i = _pendingQuestions.indexOfFirst { it.requestKey == key }
        if (i >= 0) _pendingQuestions[i] = transform(_pendingQuestions[i])
    }

    private fun applyState(payload: JsonElement) {
        if (payload.obj == null) return
        val next = AcpChatSnapshot(payload)
        val previousError = snapshot?.error
        val phase = next.phase
        if (phase == AcpChatPhase.Starting || phase == AcpChatPhase.Exited || phase == AcpChatPhase.Failed) {
            _pendingPermissions.clear()
            _pendingQuestions.clear()
        }
        if (phase == AcpChatPhase.Starting) usage = null
        if (phase.isTerminal) replay = null
        snapshot = next
        val error = next.error
        if (error != null && error != previousError) push(ChatItemKind.Notice(error))
    }

    private fun applyTurnEnded(payload: JsonElement) {
        // 回合结束后审批卡必然失效（agent 已用 cancelled 收场）。
        _pendingPermissions.clear()
        _pendingQuestions.clear()
        closeOpenThought()
        val reason = payload["stopReason"].string ?: "end_turn"
        if (reason != "end_turn") {
            val label = stopReasonLabel(reason)
            push(ChatItemKind.Notice(payload["error"].string?.let { "$label：$it" } ?: label))
        }
    }

    private fun applyHistoryReplay(payload: JsonElement) {
        val sessionId = payload["acpSessionId"].string ?: return
        when (payload["phase"].string) {
            "begin" -> replay = Replay(acpSessionId = sessionId, prefixLength = _items.size)
            "commit" -> {
                val r = replay?.takeIf { it.acpSessionId == sessionId } ?: return
                val kept = _items.take(r.prefixLength)
                _items.clear()
                _items += kept
                _items += r.items
                replay = null
            }
            "abort" -> if (replay?.acpSessionId == sessionId) replay = null
        }
    }

    private fun applyTerminalOutput(payload: JsonElement) {
        val id = payload["terminalId"].string ?: return
        _terminals[id] = AcpTerminalOutput(
            terminalId = id, output = payload["output"].string ?: "",
            truncated = payload["truncated"].bool ?: false, exitCode = payload["exitStatus"]["exitCode"].int,
        )
    }

    private fun applyNotification(payload: JsonElement) {
        when (payload["method"].string) {
            "ccpanes/load-failed", "ccpanes/load-unsupported" ->
                // 续接降级必须可见：静默降级 = 用户以为上下文还在。
                push(ChatItemKind.Notice("未能续接历史对话，已开始新会话"))
            "ccpanes/auto-approved" -> {
                val call = payload["params"]["toolCall"]
                val kind = payload["resolvedKind"].string ?: call["kind"].string ?: "other"
                val label = AcpToolCall.kindLabel(kind)
                val title = call["title"].string
                if (!title.isNullOrEmpty()) {
                    push(ChatItemKind.Notice("已自动放行：$title（$label）"))
                } else {
                    push(ChatItemKind.Notice("已自动放行一次${label}操作"))
                }
            }
        }
    }

    // endregion

    // region update（ACP `session/update` params 原样透传，按 `update.sessionUpdate` 分派）

    private fun applyUpdate(payload: JsonElement) {
        val update = payload["update"]
        val variant = update["sessionUpdate"].string ?: return
        val parent = update["_meta"]["claudeCode"]["parentToolUseId"].string
        when (variant) {
            "agent_message_chunk" -> appendChunk(update["content"], assistant = true, parent = parent)
            "agent_thought_chunk" -> appendChunk(update["content"], assistant = false, parent = parent)
            "user_message_chunk" -> appendUserChunk(update["content"])
            "tool_call", "tool_call_update" -> upsertToolCall(update!!, parent)
            "plan" -> upsertPlan(
                (update["entries"].array ?: emptyList()).mapNotNull { e ->
                    val content = e["content"].string ?: return@mapNotNull null
                    AcpPlanEntry(content = content, priority = e["priority"].string, status = e["status"].string)
                },
            )
            "available_commands_update" ->
                availableCommands = (update["availableCommands"].array ?: emptyList()).mapNotNull { it["name"].string }
            "current_mode_update" ->
                update["currentModeId"].string?.let { mode -> snapshot = snapshot?.withCurrentMode(mode) }
            "usage_update" -> {
                val used = update["used"].int ?: return
                val size = update["size"].int?.takeIf { it > 0 } ?: return
                usage = AcpUsage(used = maxOf(0, used), size = size)
            }
            "session_info_update", "config_option_update" -> Unit // 标题 / 配置项由后端写进快照与历史 meta，不是对话内容
            // 未知变体保持可见（v1→v2 协议漂移探针），同类只提示一次。
            else -> pushOnce("[ACP] 未渲染的更新类型: $variant")
        }
    }

    private fun appendChunk(block: JsonElement?, assistant: Boolean, parent: String?) {
        if (block["type"].string == "image") {
            push(ChatItemKind.Image(mimeType = block["mimeType"].string ?: "image/png"), parent)
            return
        }
        val text = contentText(block)
        if (text.isEmpty()) return
        val items = content
        val last = items.lastOrNull()
        if (last != null && last.parentToolCallId == parent) {
            val kind = last.kind
            if (assistant && kind is ChatItemKind.Assistant) {
                items[items.lastIndex] = last.copy(kind = ChatItemKind.Assistant(kind.text + text))
                return
            }
            if (!assistant && kind is ChatItemKind.Thought && !kind.done) {
                items[items.lastIndex] = last.copy(kind = ChatItemKind.Thought(kind.text + text, done = false))
                return
            }
        }
        push(if (assistant) ChatItemKind.Assistant(text) else ChatItemKind.Thought(text, done = false), parent)
    }

    /**
     * 用户消息回显：先抵消本地乐观插入的同文本（避免重复气泡），
     * 其余（桌面端发出的 prompt、session/load 历史回放）按正常用户气泡收下。
     */
    private fun appendUserChunk(block: JsonElement?) {
        ChatImage.fromBlock(block)?.let { return appendUserImage(it) }
        var text = contentText(block)
        if (text.isEmpty()) return
        // 交接上下文块的回显 / 历史回放：已由 user_prompt 折成提示，这里不重复上屏。
        if (ChatHandoff.isContext(text)) return
        if (replay == null) {
            val i = _items.indexOfLast { !it.echoRemaining.isNullOrEmpty() }
            if (i >= 0) {
                val remaining = _items[i].echoRemaining!!
                if (remaining.startsWith(text)) {
                    _items[i] = _items[i].copy(echoRemaining = remaining.substring(text.length))
                    return
                }
                if (text.startsWith(remaining)) {
                    _items[i] = _items[i].copy(echoRemaining = "")
                    text = text.substring(remaining.length)
                    if (text.isEmpty()) return
                }
            }
        }
        val items = content
        val last = items.lastOrNull()
        val kind = last?.kind
        if (last != null && kind is ChatItemKind.User && last.echoRemaining == null) {
            items[items.lastIndex] = last.copy(kind = ChatItemKind.User(kind.text + text))
        } else {
            push(ChatItemKind.User(text))
        }
    }

    /**
     * 用户消息里的图片块（适配器回显 / session/load 历史回放）：
     * 紧跟在一条已带图片的结构化用户消息（`user_prompt`）后面 → 视为回显吞掉；
     * 否则并进最后一条用户气泡，没有就新起一条只有图片的气泡。
     */
    private fun appendUserImage(image: ChatImage) {
        val items = content
        val last = items.lastOrNull()
        if (last != null && last.kind is ChatItemKind.User) {
            if (last.promptId != null && last.images.isNotEmpty()) return // 回显
            if (last.echoRemaining.isNullOrEmpty()) {
                items[items.lastIndex] = last.copy(images = last.images + image)
                return
            }
        }
        closeOpenThought()
        content += ChatItem(id = makeId(), kind = ChatItemKind.User(""), images = listOf(image))
    }

    private fun upsertToolCall(update: JsonElement, parent: String?) {
        val id = update["toolCallId"].string ?: return
        val items = content
        for (i in items.indices.reversed()) {
            val kind = items[i].kind
            if (kind is ChatItemKind.ToolCall && kind.call.toolCallId == id) {
                items[i] = items[i].copy(kind = ChatItemKind.ToolCall(kind.call.merge(update)))
                return
            }
        }
        // 没见过 tool_call 就来 update：按 ACP 容错语义当作新卡片。
        push(ChatItemKind.ToolCall(AcpToolCall(toolCallId = id).merge(update)), parent)
    }

    /** plan 整表替换最近一张 plan 卡；没有则新建。 */
    private fun upsertPlan(entries: List<AcpPlanEntry>) {
        val items = content
        val i = items.indexOfLast { it.kind is ChatItemKind.Plan }
        if (i >= 0) items[i] = items[i].copy(kind = ChatItemKind.Plan(entries)) else push(ChatItemKind.Plan(entries))
    }

    // endregion

    // region Item plumbing

    private fun makeId(): String {
        nextId += 1
        return "i$nextId"
    }

    /** 回放未确认前只写暂存区，让旧画面保持可读。 */
    private val content: MutableList<ChatItem> get() = replay?.items ?: _items

    val contentItems: List<ChatItem> get() = content

    private fun push(kind: ChatItemKind, parent: String? = null) {
        if (kind !is ChatItemKind.Thought) closeOpenThought()
        content += ChatItem(id = makeId(), kind = kind, parentToolCallId = parent)
    }

    /** 同文案的提示只出现一次（未知协议变体探针，避免刷屏）。 */
    private fun pushOnce(text: String) {
        val notice = ChatItemKind.Notice(text)
        if (content.none { it.kind == notice }) push(notice)
    }

    private fun closeOpenThought() {
        val items = content
        val last = items.lastOrNull() ?: return
        val kind = last.kind
        if (kind is ChatItemKind.Thought && !kind.done) items[items.lastIndex] = last.copy(kind = kind.copy(done = true))
    }

    // endregion

    companion object {
        const val HANDOFF_NOTICE = "已带上之前对话的上下文（交接摘要）"

        fun stopReasonLabel(reason: String): String = when (reason) {
            "cancelled" -> "已取消本轮"
            "max_tokens" -> "输出达到长度上限"
            "max_turn_requests" -> "达到单轮请求上限"
            "refusal" -> "agent 拒绝了此请求"
            else -> "[$reason]"
        }

        /** 从 ContentBlock 提取可显示文本；非 text 变体降级为类型占位。 */
        fun contentText(block: JsonElement?): String {
            if (block == null) return ""
            block["text"].string?.let { return it }
            return block["type"].string?.let { "[$it]" } ?: ""
        }
    }
}
