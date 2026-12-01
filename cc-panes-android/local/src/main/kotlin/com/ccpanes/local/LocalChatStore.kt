package com.ccpanes.local

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import java.io.File
import java.time.Duration
import java.time.Instant
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

/**
 * 本机对话：每条一个 JSON（`CCPanesLocal/chats/<id>.json`），在手机上直连 LLM 流式生成。
 * 列表行（[listItems]）按合并「对话」列表的形状给出，所属电脑是伪电脑「本机 Android」。
 *
 * 所有方法在 [scope] 的调度线程上调用（App 里是主线程，与 iOS 的 `@MainActor` 同口径）；生成任务也跑在 [scope] 上。
 */
class LocalChatStore(
    val directory: File,
    val providers: LocalProviderStore,
    val client: LLMClient = LLMClient(),
    private val scope: CoroutineScope,
) {
    var chats: List<LocalChat> by mutableStateOf(emptyList())
        private set

    /** 正在生成的对话 id。 */
    var generating: Set<String> by mutableStateOf(emptySet())
        private set

    private val tasks = mutableMapOf<String, Job>()
    private val lastPersist = mutableMapOf<String, Instant>()

    /** 编码 + 写盘在后台串行执行（长对话流式中每 1.5s 一次，主线程上做会掉帧）。 */
    private val writer = LocalChatWriter()

    init {
        reload()
    }

    fun reload() {
        LocalStorage.ensureDirectory(directory)
        val files = directory.listFiles().orEmpty()
        chats = files.filter { it.isFile && it.extension == "json" }
            .mapNotNull { LocalStorage.read(LocalChat.serializer(), it) }
            .sortedByDescending { it.updatedAt }
    }

    fun chat(id: String): LocalChat? = chats.firstOrNull { it.id == id }

    fun isGenerating(id: String): Boolean = id in generating

    val listItems: List<LocalChatListItem>
        get() = chats.map { chat ->
            LocalChatListItem(
                id = chat.id, title = chat.title, preview = chat.preview, updatedAt = chat.updatedAt,
                providerName = providers.provider(chat.providerId)?.name ?: "未知供应商",
                modelId = chat.modelId, isGenerating = chat.id in generating,
                hasError = chat.messages.lastOrNull()?.error != null,
            )
        }

    // region CRUD

    fun create(providerId: String, modelId: String, systemPrompt: String? = null): LocalChat {
        val chat = LocalChat(providerId = providerId, modelId = modelId, systemPrompt = systemPrompt)
        return upsert(chat, persist = true)
    }

    fun rename(id: String, title: String) {
        val chat = chat(id) ?: return
        val trimmed = title.trim()
        upsert(chat.copy(title = trimmed.ifEmpty { LocalChat.untitled }, titleIsCustom = trimmed.isNotEmpty()), persist = true)
    }

    fun setModel(id: String, providerId: String, modelId: String) {
        val chat = chat(id) ?: return
        upsert(chat.copy(providerId = providerId, modelId = modelId), persist = true)
    }

    fun delete(id: String) {
        cancel(id)
        chats = chats.filter { it.id != id }
        lastPersist.remove(id)
        // 删除也走同一条串行队列：排在它前面的写入完成后再删，不会被迟到的写入复活
        writer.remove(fileURL(id))
    }

    // endregion

    // region Generation

    /** 发一条消息并流式生成回复。返回 false = 正在生成 / 空消息 / 对话不存在。 */
    fun send(id: String, text: String): Boolean {
        val trimmed = text.trim()
        if (trimmed.isEmpty() || id in generating) return false
        var chat = chat(id) ?: return false
        if (!chat.titleIsCustom && chat.messages.none { it.role == LocalMessage.Role.User }) {
            chat = chat.copy(title = LocalChat.autoTitle(trimmed))
        }
        chat = chat.copy(messages = chat.messages + LocalMessage(role = LocalMessage.Role.User, text = trimmed))
        upsert(chat, persist = true)
        start(id)
        return true
    }

    /** 重试最后一轮：丢掉末尾失败 / 停止的助手消息，重新生成。 */
    fun retry(id: String) {
        if (id in generating) return
        var chat = chat(id) ?: return
        if (chat.messages.lastOrNull()?.role == LocalMessage.Role.Assistant) chat = chat.copy(messages = chat.messages.dropLast(1))
        if (chat.messages.lastOrNull()?.role != LocalMessage.Role.User) return
        upsert(chat, persist = true)
        start(id)
    }

    fun cancel(id: String) {
        tasks[id]?.cancel()
    }

    private fun start(id: String) {
        var chat = chat(id) ?: return
        val assistant = LocalMessage(role = LocalMessage.Role.Assistant, text = "", model = chat.modelId)
        val assistantId = assistant.id
        chat = upsert(chat.copy(messages = chat.messages + assistant), persist = false)
        generating = generating + id

        val request = try {
            makeRequest(chat)
        } catch (e: Exception) {
            finish(id, assistantId, LLMError.from(e))
            return
        }
        val stream = client.stream(request)
        // LAZY：先登记进 tasks 再启动，任务再快结束也不会留下过期条目
        val job = scope.launch(start = CoroutineStart.LAZY) {
            var failure: LLMError? = null
            try {
                stream.collect { applyDelta(it, id, assistantId) }
            } catch (e: Throwable) {
                failure = LLMError.from(e)
            }
            if (!isActive) failure = LLMError.Cancelled
            finish(id, assistantId, failure)
        }
        tasks[id] = job
        job.start()
    }

    private fun makeRequest(chat: LocalChat): LLMRequest {
        val provider = providers.provider(chat.providerId)
            ?: throw LLMError.Decoding("对话使用的供应商已删除，请换一个模型")
        val key = providers.apiKey(provider.id) ?: throw LLMError.MissingKey
        // 历史：跳过失败 / 空的助手消息（否则会出现连续两条 user，Anthropic 会合并、多数中转会报错）。
        val turns = chat.messages.dropLast(1).mapNotNull { message ->
            if (message.role == LocalMessage.Role.Assistant && (message.text.isEmpty() || message.error != null)) {
                null
            } else {
                LLMRequest.Turn(role = message.role, text = message.text)
            }
        }
        return LLMRequest(
            kind = provider.kind, baseURL = provider.baseURL, apiKey = key,
            model = chat.modelId, system = chat.systemPrompt, turns = normalize(turns),
        )
    }

    private fun applyDelta(delta: LLMDelta, chatId: String, assistantId: String) {
        mutateMessage(chatId, assistantId) { message ->
            when (delta) {
                is LLMDelta.Text -> message.copy(text = message.text + delta.text)
                is LLMDelta.Thinking -> message.copy(thinking = (message.thinking ?: "") + delta.text)
                is LLMDelta.Usage -> message.copy(usage = (message.usage ?: LLMUsage()).merge(delta.input, delta.output))
                is LLMDelta.Stop -> message.copy(stopReason = delta.reason)
                is LLMDelta.Model -> message.copy(model = delta.model)
            }
        }
        // 流式中节流落盘（被杀进程也不至于整段丢）。
        val last = lastPersist[chatId]
        if (last == null || Duration.between(last, Instant.now()) > PERSIST_INTERVAL) {
            chat(chatId)?.let(::persist)
        }
    }

    private fun finish(chatId: String, assistantId: String, error: LLMError?) {
        tasks.remove(chatId)
        generating = generating - chatId
        mutateMessage(chatId, assistantId) { message ->
            when (error) {
                LLMError.Cancelled -> message.copy(cancelled = true)
                null -> {
                    var done = message
                    if (done.text.isEmpty() && done.thinking.isNullOrEmpty()) done = done.copy(error = LLMError.EmptyResponse.errorDescription)
                    if (done.stopReason == "refusal") done = done.copy(error = "模型拒绝回答该请求（refusal）")
                    done
                }
                else -> message.copy(error = error.errorDescription)
            }
        }
        chat(chatId)?.let(::persist)
    }

    private fun mutateMessage(chatId: String, messageId: String, body: (LocalMessage) -> LocalMessage) {
        val current = chats
        val chatIndex = current.indexOfFirst { it.id == chatId }
        if (chatIndex < 0) return
        val chat = current[chatIndex]
        val messageIndex = chat.messages.indexOfLast { it.id == messageId }
        if (messageIndex < 0) return
        val messages = chat.messages.toMutableList()
        messages[messageIndex] = body(messages[messageIndex])
        val next = current.toMutableList()
        next[chatIndex] = chat.copy(messages = messages, updatedAt = Instant.now())
        chats = next
    }

    // endregion

    // region Persistence

    private fun upsert(chat: LocalChat, persist: Boolean): LocalChat {
        val updated = chat.copy(updatedAt = Instant.now())
        val next = chats.toMutableList()
        val index = next.indexOfFirst { it.id == updated.id }
        if (index >= 0) next[index] = updated else next.add(0, updated)
        chats = next.sortedByDescending { it.updatedAt }
        if (persist) persist(updated)
        return updated
    }

    private fun persist(chat: LocalChat) {
        lastPersist[chat.id] = Instant.now()
        writer.write(chat, fileURL(chat.id))
    }

    /** 等待已排队的写盘 / 删除全部落地（测试、退出前用）。 */
    suspend fun flushPersistence() {
        writer.flush()
    }

    fun fileURL(id: String): File {
        // id 只用自己生成的 UUID；防御性过滤路径字符。
        val safe = id.filter { it.isLetterOrDigit() || it == '-' }
        return File(directory, "$safe.json")
    }

    // endregion

    companion object {
        private val PERSIST_INTERVAL: Duration = Duration.ofMillis(1500)

        /** 合并相邻同角色轮次（用户连发两条、中间那条失败时）。 */
        fun normalize(turns: List<LLMRequest.Turn>): List<LLMRequest.Turn> {
            val result = mutableListOf<LLMRequest.Turn>()
            for (turn in turns) {
                val last = result.lastOrNull()
                if (last != null && last.role == turn.role) {
                    result[result.size - 1] = last.copy(text = last.text + "\n\n" + turn.text)
                } else {
                    result.add(turn)
                }
            }
            return result
        }
    }
}

/**
 * 本机对话的后台串行写盘队列：单一消费者按入队顺序执行（FIFO），保证同一对话的旧快照不会覆盖新快照。
 * 入队是同步的（调用线程只传一个不可变快照的引用），JSON 编码与原子写都在后台消费者上。
 */
class LocalChatWriter {
    private sealed interface Op {
        class Write(val chat: LocalChat, val file: File) : Op
        class Remove(val file: File) : Op
        class Flush(val done: CompletableDeferred<Unit>) : Op
    }

    private val queue = Channel<Op>(Channel.UNLIMITED)

    init {
        // 消费者只引用 channel，不引用 writer / store；挂起在 receive 上不占线程
        val queue = queue
        CoroutineScope(SupervisorJob() + Dispatchers.IO).launch {
            for (op in queue) perform(op)
        }
    }

    fun write(chat: LocalChat, file: File) {
        queue.trySend(Op.Write(chat, file))
    }

    fun remove(file: File) {
        queue.trySend(Op.Remove(file))
    }

    /** 等排在前面的操作全部执行完。 */
    suspend fun flush() {
        val done = CompletableDeferred<Unit>()
        queue.trySend(Op.Flush(done))
        done.await()
    }

    private companion object {
        fun perform(op: Op) {
            when (op) {
                is Op.Write -> runCatching { LocalStorage.write(LocalChat.serializer(), op.chat, op.file) }
                is Op.Remove -> runCatching { op.file.delete() }
                is Op.Flush -> op.done.complete(Unit)
            }
        }
    }
}
