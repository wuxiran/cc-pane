package com.ccpanes.local

import com.ccpanes.core.BuildTarget
import com.ccpanes.core.parseISO8601
import java.time.Instant
import java.util.UUID
import kotlinx.serialization.KSerializer
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.SerializationException
import kotlinx.serialization.descriptors.PrimitiveKind
import kotlinx.serialization.descriptors.PrimitiveSerialDescriptor
import kotlinx.serialization.descriptors.SerialDescriptor
import kotlinx.serialization.encoding.Decoder
import kotlinx.serialization.encoding.Encoder

// 手机本地会话（docs/112 §6）：手机直连 LLM API，不需要电脑在线。
// 这里是纯数据：供应商元数据（不含密钥）、对话与消息。密钥只在密钥库（LocalProviderStore）。

/** 手机能直连的协议。[rawValue] 与桌面导出接口的 `protocol` 字段一致。 */
@Serializable
enum class LLMProtocol(val rawValue: String) {
    /** Anthropic Messages API：`POST {base}/v1/messages`（SSE）。 */
    @SerialName("anthropic")
    Anthropic("anthropic"),

    /** OpenAI 兼容 Chat Completions：`POST {base}/chat/completions`（SSE）。 */
    @SerialName("openai_chat")
    OpenAIChat("openai_chat"),
    ;

    val id: String get() = rawValue

    val label: String
        get() = when (this) {
            Anthropic -> "Anthropic Messages"
            OpenAIChat -> "OpenAI 兼容（Chat Completions）"
        }

    val shortLabel: String
        get() = when (this) {
            Anthropic -> "Anthropic"
            OpenAIChat -> "OpenAI"
        }

    /** 手动添加时的默认地址。 */
    val defaultBaseURL: String
        get() = when (this) {
            Anthropic -> "https://api.anthropic.com"
            OpenAIChat -> "https://api.openai.com/v1"
        }

    companion object {
        fun fromRawValue(raw: String): LLMProtocol? = entries.firstOrNull { it.rawValue == raw }
    }
}

/** 落盘用的时间：ISO-8601 字符串（与 iOS 的 `.iso8601` 同形，保留到毫秒）。 */
internal object InstantIso8601Serializer : KSerializer<Instant> {
    override val descriptor: SerialDescriptor = PrimitiveSerialDescriptor("com.ccpanes.local.Instant", PrimitiveKind.STRING)

    override fun serialize(encoder: Encoder, value: Instant) = encoder.encodeString(value.toString())

    override fun deserialize(decoder: Decoder): Instant {
        val text = decoder.decodeString()
        return parseISO8601(text) ?: throw SerializationException("不是 ISO-8601 时间：$text")
    }
}

internal fun newId(): String = UUID.randomUUID().toString().uppercase()

@Serializable
data class LocalModel(
    val id: String,
    val label: String? = null,
) {
    val displayName: String get() = label?.takeIf { it.isNotEmpty() } ?: id
}

/** 本机供应商元数据（`providers.json`）。**没有密钥字段**——密钥按 `id` 存密钥库。 */
@Serializable
data class LocalProvider(
    val id: String = newId(),
    val name: String,
    val kind: LLMProtocol,
    val baseURL: String,
    val models: List<LocalModel> = emptyList(),
    val defaultModelId: String? = null,
    /** 来自哪台电脑（导入时记下电脑名；手动添加为 null）。 */
    val sourceComputer: String? = null,
    /** 来源电脑的地址簿 id（去重键；电脑改名 / 两台同名电脑都不会串）。旧数据为 null，按名字兜底匹配一次后补上。 */
    val sourceComputerId: String? = null,
    /** 桌面端的供应商 id：同一台电脑重复导入时按它覆盖而不是新增一条。 */
    val originId: String? = null,
    @Serializable(with = InstantIso8601Serializer::class)
    val updatedAt: Instant = Instant.now(),
) {
    /** 新对话默认用的模型：显式默认 → 第一条 → 空（需要用户填）。 */
    val preferredModelId: String?
        get() = defaultModelId?.takeIf { it.isNotEmpty() } ?: models.firstOrNull()?.id
}

@Serializable
data class LLMUsage(
    val inputTokens: Int? = null,
    val outputTokens: Int? = null,
) {
    val isEmpty: Boolean get() = inputTokens == null && outputTokens == null

    /** 合并流里分批到达的用量（Anthropic：开头给输入、结尾给输出）。 */
    fun merge(input: Int?, output: Int?): LLMUsage =
        LLMUsage(inputTokens = input ?: inputTokens, outputTokens = output ?: outputTokens)
}

@Serializable
data class LocalMessage(
    val id: String = newId(),
    val role: Role,
    val text: String,
    val thinking: String? = null,
    @Serializable(with = InstantIso8601Serializer::class)
    val createdAt: Instant = Instant.now(),
    /** 实际应答的模型（服务端回报）。 */
    val model: String? = null,
    val usage: LLMUsage? = null,
    val stopReason: String? = null,
    /** 失败原因（中文，已映射）；有值时 UI 显示错误条与「重试」。 */
    val error: String? = null,
    /** 被用户停止。 */
    val cancelled: Boolean? = null,
) {
    @Serializable
    enum class Role(val rawValue: String) {
        @SerialName("user")
        User("user"),

        @SerialName("assistant")
        Assistant("assistant"),
    }
}

/** 一条本地对话（`chats/<id>.json`）。 */
@Serializable
data class LocalChat(
    val id: String = newId(),
    val title: String = untitled,
    /** 用户改过名后不再按首条消息自动起标题。 */
    val titleIsCustom: Boolean = false,
    val providerId: String,
    val modelId: String,
    val systemPrompt: String? = null,
    @Serializable(with = InstantIso8601Serializer::class)
    val createdAt: Instant = Instant.now(),
    @Serializable(with = InstantIso8601Serializer::class)
    val updatedAt: Instant = createdAt,
    val messages: List<LocalMessage> = emptyList(),
) {
    /** 合计用量（所有助手消息）。 */
    val totalUsage: LLMUsage
        get() = messages.fold(LLMUsage()) { total, message ->
            val usage = message.usage ?: return@fold total
            LLMUsage(
                inputTokens = usage.inputTokens?.let { (total.inputTokens ?: 0) + it } ?: total.inputTokens,
                outputTokens = usage.outputTokens?.let { (total.outputTokens ?: 0) + it } ?: total.outputTokens,
            )
        }

    val preview: String
        get() {
            val last = messages.lastOrNull { it.text.isNotEmpty() } ?: return ""
            return last.text.replace("\n", " ").prefixCodePoints(80)
        }

    companion object {
        const val untitled = "新对话"

        /** 首条用户消息 → 标题：取首个非空行，压缩空白，最多 24 个字符。 */
        fun autoTitle(text: String): String {
            val line = text.lineSequence().map { it.trim() }.firstOrNull { it.isNotEmpty() } ?: ""
            val collapsed = line.split(Regex("\\s+")).filter { it.isNotEmpty() }.joinToString(" ")
            if (collapsed.isEmpty()) return untitled
            return if (collapsed.codePointCount(0, collapsed.length) > 24) collapsed.prefixCodePoints(24) + "…" else collapsed
        }
    }
}

/** 按码点截断（不把 emoji 的代理对切成两半）。 */
internal fun String.prefixCodePoints(count: Int): String =
    if (codePointCount(0, length) <= count) this else substring(0, offsetByCodePoints(0, count))

/** 给合并后的「对话」列表用的一行：本机对话被当作一台伪电脑「本机 Android」。 */
data class LocalChatListItem(
    val id: String,
    val title: String,
    val preview: String,
    val updatedAt: Instant,
    val providerName: String,
    val modelId: String,
    val isGenerating: Boolean,
    val hasError: Boolean,
) {
    val computerId: String get() = Companion.computerId
    val computerName: String get() = Companion.computerName

    companion object {
        /** 伪电脑 id（iOS 是 `local-iphone`）。 */
        const val computerId = "local-android"
        const val computerName = "本机 ${BuildTarget.deviceName}"
    }
}
