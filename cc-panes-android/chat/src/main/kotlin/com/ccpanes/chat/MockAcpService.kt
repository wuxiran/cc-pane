package com.ccpanes.chat

import com.ccpanes.core.AcpChatSummary
import com.ccpanes.core.AcpEngineInfo
import com.ccpanes.core.AcpEngineStyle
import java.util.UUID
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull

/**
 * 进程内假后端（iOS `-acpMock YES`）：每个 chat 一条带 seq 的事件环 + 订阅者，
 * 语义同契约 §3.4——补发 `seq > afterSeq` → `synchronized` → 实时。剧本按延时追加事件。
 *
 * @param resolveAfterSeconds > 0 时，审批卡出现这么多秒后模拟「电脑端已处理」（iOS `-acpMockResolveAfter`）。
 * @param scriptDelayMs 演示剧本每一步的基准延时（测试里调小）。
 */
class MockAcpService(
    private val resolveAfterSeconds: Int = 0,
    private val scriptDelayMs: Int = 90,
    private val scope: CoroutineScope = CoroutineScope(SupervisorJob() + Dispatchers.Default),
) : AcpService {
    private class Chat(
        var summary: AcpChatSummary,
        var started: Boolean = false,
        val instant: Boolean = false,
    ) {
        val events = mutableListOf<AcpEvent>()
        val subscribers = mutableMapOf<String, Channel<AcpFrame>>()
        var waiting: CompletableDeferred<Unit>? = null
        var waitingKey: String? = null

        /** configOptions 当前值（configId → value）。 */
        val config = mutableMapOf<String, String>()
    }

    private val lock = Any()
    private val chats = mutableMapOf<String, Chat>()

    init {
        val cwd = "/Users/dev/workspace/cc-pane"
        val now = System.currentTimeMillis()
        chats["mock-live"] = Chat(
            AcpChatSummary(
                chatId = "mock-live", engineId = "claude", cwd = cwd, title = "给 OutputSequencer 补 reset 测试",
                acpSessionId = "acp-mock-live", status = "generating", lastSeq = 0, origin = "desktop",
                updatedAt = now, pendingPermissions = 1,
            ),
        )
        chats["mock-done"] = Chat(
            AcpChatSummary(
                chatId = "mock-done", engineId = "codex", cwd = "/Users/dev/workspace/cc-panes-ios",
                title = "检查 iOS 重连退避", acpSessionId = "acp-mock-done", status = "ready", lastSeq = 0,
                origin = "mobile", updatedAt = now - 600_000,
            ),
            instant = true,
        )
        chats["bot-reviewer"] = Chat(
            AcpChatSummary(
                chatId = "bot-reviewer", engineId = "claude", cwd = cwd, title = "代码评审 Bot",
                acpSessionId = "acp-bot-reviewer", status = "ready", lastSeq = 0, origin = "bot",
                updatedAt = now - 1_200_000, pendingPermissions = 0, botId = "reviewer",
            ),
            instant = true,
        )
    }

    // region REST

    override suspend fun engines(): List<AcpEngineInfo> = listOf(
        AcpEngineInfo(id = "claude", label = "Claude", available = true, requirement = "npx @zed-industries/claude-code-acp"),
        AcpEngineInfo(id = "codex", label = "Codex", available = true, requirement = "npx @zed-industries/codex-acp"),
        AcpEngineInfo(id = "gemini", label = "Gemini", available = false, requirement = "需要安装 gemini CLI"),
    )

    override suspend fun chats(): List<AcpChatSummary> = synchronized(lock) {
        chats.values.map { it.summary }.sortedByDescending { it.updatedAt ?: 0 }
    }

    override suspend fun history(): List<AcpHistoryEntry> {
        val day = 86_400_000L
        val now = System.currentTimeMillis()
        return listOf(
            AcpHistoryEntry(
                acpSessionId = "hist-1", engineId = "claude", cwd = "/Users/dev/workspace/cc-pane",
                title = "重构 MirrorState 分组逻辑", createdAt = now - 2 * day, updatedAt = now - day,
            ),
            AcpHistoryEntry(
                acpSessionId = "hist-2", engineId = "gemini", cwd = "/Users/dev/notes",
                title = "整理周报", createdAt = now - 5 * day, updatedAt = now - 4 * day,
            ),
        )
    }

    override suspend fun create(engineId: String, cwd: String, resumeAcpSessionId: String?): AcpChatSnapshot {
        val id = "mobile-${UUID.randomUUID().toString().take(8).lowercase()}"
        val state = MockAcpScript.state(id, engineId, cwd, "ready")
        synchronized(lock) {
            chats[id] = Chat(
                AcpChatSummary(
                    chatId = id, engineId = engineId, cwd = cwd, title = null, acpSessionId = "acp-$id",
                    status = "ready", lastSeq = 0, origin = "mobile", updatedAt = System.currentTimeMillis(),
                ),
                started = true,
            )
            append(id, "state", state)
            if (resumeAcpSessionId != null) {
                append(id, "notification", jsonOf(mapOf("method" to "ccpanes/load-unsupported")))
            }
        }
        return AcpChatSnapshot(state)
    }

    override suspend fun detail(chatId: String): AcpChatDetail = synchronized(lock) {
        val chat = chats[chatId] ?: throw AcpError.Other("对话不存在")
        AcpChatDetail(AcpChatSnapshot(stateOf(chatId, chat.summary.status ?: "ready")), chat.events.lastOrNull()?.seq)
    }

    override suspend fun prompt(chatId: String, text: String, promptId: String) =
        prompt(chatId, text, emptyList(), promptId)

    override suspend fun prompt(chatId: String, text: String, images: List<PromptImage>, promptId: String) {
        run(chatId, replySteps(chatId, text, images, promptId))
    }

    /** mock 换引擎：同目录新建目标引擎对话；摘要只按上传条目计数（不经电脑端规则）。 */
    override suspend fun handoff(
        sourceChatId: String,
        targetEngineId: String,
        items: List<JsonElement>,
        dryRun: Boolean,
    ): ChatHandoffResult {
        val source = synchronized(lock) { chats[sourceChatId]?.summary }
            ?: throw AcpError.Other("原对话已不在电脑端运行，无法接续")
        if (source.engineId == targetEngineId) throw AcpError.Other("这个对话已经在用这个引擎了")
        val from = AcpEngineStyle.label(source.engineId)
        val to = AcpEngineStyle.label(targetEngineId)
        fun count(type: String) = items.count { it["type"].string == type }
        val context = if (items.isEmpty()) null else
            "${ChatHandoff.CONTEXT_PREFIX}\n（mock）$from → $to：${items.size} 条对话条目\n</handoff_context>"
        val preview = context?.let {
            ChatHandoffPreview(
                fromLabel = from, toLabel = to, userMessages = count("user"), assistantMessages = count("assistant"),
                omittedMessages = 0, fileCount = 0, files = emptyList(), contextChars = it.length,
            )
        }
        val cwd = source.cwd ?: ""
        val result = ChatHandoffResult(
            dryRun = dryRun, targetEngineId = targetEngineId, cwd = cwd, fromLabel = from, toLabel = to,
            preview = preview, context = context,
        )
        if (dryRun) return result
        return result.copy(chatId = create(targetEngineId, cwd, null).chatId)
    }

    override suspend fun prompt(
        chatId: String,
        text: String,
        images: List<PromptImage>,
        promptId: String,
        context: String,
    ) {
        val steps = replySteps(chatId, text, images, promptId).toMutableList()
        steps[0] = MockAcpScript.Step.Emit(
            0, "user_prompt",
            jsonOf(
                mapOf(
                    "promptId" to promptId, "origin" to "mobile",
                    "blocks" to listOf(mapOf("type" to "text", "text" to context), mapOf("type" to "text", "text" to text)),
                ),
            ),
        )
        run(chatId, steps)
    }

    private fun replySteps(chatId: String, text: String, images: List<PromptImage>, promptId: String) = synchronized(lock) {
        val chat = chats[chatId] ?: throw AcpError.Other("对话不存在")
        val s = chat.summary
        MockAcpScript.reply(chatId, s.engineId, s.cwd ?: "", text, images, promptId, chat.config.toMap())
    }

    override suspend fun setConfigOption(chatId: String, configId: String, value: String): Unit = synchronized(lock) {
        val chat = chats[chatId] ?: throw AcpError.Other("对话不存在")
        chat.config[configId] = value
        append(chatId, "state", stateOf(chatId, chat.summary.status ?: "ready"))
    }

    /** 调用方已持锁。 */
    private fun stateOf(chatId: String, phase: String): JsonElement {
        val chat = chats[chatId] ?: return JsonNull
        return MockAcpScript.state(chatId, chat.summary.engineId, chat.summary.cwd ?: "", phase, chat.config.toMap())
    }

    override suspend fun cancel(chatId: String) = emit(chatId, "turn_ended", jsonOf(mapOf("stopReason" to "cancelled")))

    override suspend fun setMode(chatId: String, modeId: String) = emit(
        chatId, "update", MockAcpScript.update(mapOf("sessionUpdate" to "current_mode_update", "currentModeId" to modeId)),
    )

    override suspend fun setModel(chatId: String, modelId: String) = Unit

    override suspend fun respondPermission(chatId: String, requestKey: String, optionId: String?) {
        delay(250)
        resolve(chatId, requestKey, optionId, by = "mobile")
    }

    override suspend fun respondElicitation(chatId: String, requestKey: String, response: JsonElement) =
        emit(chatId, "elicitation_resolved", jsonOf(mapOf("requestKey" to requestKey, "by" to "mobile")))

    override suspend fun stop(chatId: String): Unit = synchronized(lock) {
        if (chats[chatId] != null) append(chatId, "state", stateOf(chatId, "exited"))
    }

    /** 通讯录 mock：Bot 首条消息按需拉起 `bot-{id}` 对话（同 BotService::ensure_started），再走普通剧本。 */
    fun ensureBotChat(chatId: String, botId: String, engineId: String, cwd: String, title: String): Unit = synchronized(lock) {
        if (chats[chatId] != null) return
        chats[chatId] = Chat(
            AcpChatSummary(
                chatId = chatId, engineId = engineId, cwd = cwd, title = title, acpSessionId = "acp-$chatId",
                status = "ready", lastSeq = 0, origin = "bot", updatedAt = System.currentTimeMillis(),
                pendingPermissions = 0, botId = botId,
            ),
            started = true, instant = true,
        )
        append(chatId, "state", stateOf(chatId, "ready"))
    }

    // endregion

    // region Stream

    override fun openStream(chatId: String, afterSeq: Int): Flow<AcpFrame> = flow {
        val channel = Channel<AcpFrame>(Channel.UNLIMITED)
        val id = UUID.randomUUID().toString()
        val shouldStart = synchronized(lock) {
            val chat = chats[chatId]
            if (chat == null) {
                channel.trySend(AcpFrame.Closed(404))
                channel.close()
                return@synchronized false
            }
            for (event in chat.events) if (event.seq > afterSeq) channel.trySend(AcpFrame.Event(event))
            channel.trySend(AcpFrame.Synchronized(chat.events.lastOrNull()?.seq ?: 0))
            chat.subscribers[id] = channel
            val first = !chat.started
            chat.started = true
            first
        }
        if (shouldStart) startScript(chatId)
        try {
            for (frame in channel) emit(frame)
        } finally {
            synchronized(lock) { chats[chatId]?.subscribers?.remove(id) }
        }
    }

    private fun startScript(chatId: String) {
        val steps = synchronized(lock) {
            val chat = chats[chatId] ?: return
            val s = chat.summary
            MockAcpScript.turn(
                chatId, s.engineId, s.cwd ?: "", prompt = "帮我给 OutputSequencer 加一个 reset 的单元测试",
                delay = if (chat.instant) 0 else scriptDelayMs,
            )
        }
        run(chatId, steps)
    }

    private fun run(chatId: String, steps: List<MockAcpScript.Step>) {
        scope.launch {
            for (step in steps) {
                when (step) {
                    is MockAcpScript.Step.Emit -> {
                        if (step.delayMs > 0) delay(step.delayMs.toLong())
                        emit(chatId, step.kind, step.payload)
                    }
                    is MockAcpScript.Step.AwaitPermission -> waitPermission(chatId, step.requestKey)
                }
            }
        }
    }

    private suspend fun waitPermission(chatId: String, key: String) {
        val waiting = synchronized(lock) {
            val chat = chats[chatId] ?: return
            if (chat.instant) {
                append(chatId, "permission_resolved", jsonOf(mapOf("requestKey" to key, "optionId" to "allow", "by" to "desktop")))
                return
            }
            CompletableDeferred<Unit>().also {
                chat.waiting = it
                chat.waitingKey = key
            }
        }
        if (resolveAfterSeconds > 0) {
            scope.launch {
                delay(resolveAfterSeconds * 1000L)
                resolve(chatId, key, optionId = "allow", by = "desktop")
            }
        }
        waiting.await()
    }

    /** 审批完成（本机回复或模拟「电脑端已处理」）：广播 permission_resolved 并推进剧本。 */
    private fun resolve(chatId: String, requestKey: String, optionId: String?, by: String) {
        synchronized(lock) {
            val chat = chats[chatId] ?: return
            val waiting = chat.waiting
            if (chat.waitingKey != requestKey || waiting == null) return
            chat.waiting = null
            chat.waitingKey = null
            chat.summary = chat.summary.copy(pendingPermissions = 0)
            val payload = mutableMapOf<String, Any?>("requestKey" to requestKey, "by" to by)
            if (optionId != null) payload["optionId"] = optionId
            append(chatId, "permission_resolved", jsonOf(payload))
            waiting.complete(Unit)
        }
    }

    private fun emit(chatId: String, kind: String, payload: JsonElement): Unit = synchronized(lock) { append(chatId, kind, payload) }

    /** 调用方已持锁。 */
    private fun append(chatId: String, kind: String, payload: JsonElement) {
        val chat = chats[chatId] ?: return
        val event = AcpEvent(seq = (chat.events.lastOrNull()?.seq ?: 0) + 1, kind = kind, payload = payload)
        chat.events += event
        var summary = chat.summary.copy(lastSeq = event.seq)
        if (kind == "state") payload["phase"].string?.let { summary = summary.copy(status = it) }
        chat.summary = summary
        for (subscriber in chat.subscribers.values) subscriber.trySend(AcpFrame.Event(event))
    }

    // endregion

    companion object {
        /** 进程内共用的 mock（多个页面看到同一份假数据）。 */
        val shared: MockAcpService by lazy { MockAcpService() }
    }
}
