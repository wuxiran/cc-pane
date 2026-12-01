package com.ccpanes.chat

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlin.time.Duration
import kotlin.time.Duration.Companion.milliseconds
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** 识别后端事件（已在主线程投递）。 */
sealed interface SpeechEvent {
    /** 实时识别中的全文（每次是到目前为止的整段，不是增量）。 */
    data class Partial(val text: String) : SpeechEvent

    /** 最终结果（停止后或系统判定说完）。 */
    data class Final(val text: String) : SpeechEvent

    /** 安静结束：没听到说话 / 被取消，不提示。 */
    data object Ended : SpeechEvent

    /** 出错，带给用户看的原因。 */
    data class Failed(val message: String) : SpeechEvent
}

/** 权限 / 可用性检查结果。 */
enum class SpeechAuthorization {
    Granted, SpeechDenied, MicDenied, Restricted, Unavailable;

    /** 拒绝时给用户看的说明；Granted 为 null。 */
    val message: String?
        get() = when (this) {
            Granted -> null
            SpeechDenied -> "未获得「语音识别」权限。请到「设置 → CC-Panes」中打开「语音识别」后再试。"
            MicDenied -> "未获得「麦克风」权限。请到系统「设置 → 应用 → CC-Panes → 权限」中打开「麦克风」后再试。"
            Restricted -> "此设备限制了语音识别。"
            Unavailable -> "语音识别当前不可用：可能需要联网，或在系统设置中安装 / 启用语音识别服务（如 Google 语音服务）。"
        }

    /** 是否值得给「打开设置」按钮（用户可以自己去改）。 */
    val canOpenSettings: Boolean get() = this == SpeechDenied || this == MicDenied
}

sealed class SpeechBackendError(message: String) : Exception(message) {
    class RecognizerUnavailable : SpeechBackendError("语音识别当前不可用（可能需要联网或在系统设置中启用语音识别服务）")

    class NoMicrophone : SpeechBackendError("没有可用的麦克风输入")
}

/** 语音识别后端：系统实现见 `SystemSpeechBackend`（Android `SpeechRecognizer`），测试用假实现。全部在主线程调用。 */
interface SpeechBackend {
    suspend fun authorize(): SpeechAuthorization

    /** 开始录音 + 识别；事件在主线程回调。启动失败抛异常（`message` 给用户看）。 */
    fun start(onEvent: (SpeechEvent) -> Unit)

    /** 停止录音，等最终结果（之后仍可能来 [SpeechEvent.Final]）。 */
    fun finish()

    /** 立即停止并释放（识别器），幂等。 */
    fun cancel()
}

/**
 * 语音转录（输入框麦克风）：点一下开始、再点停止，识别出的文字经 `onCommit` 追加进草稿，不自动发送。
 * 状态机与后端分离，便于用假后端测试；界面只读 [phase] / [partial] / [alert]。
 *
 * @param finishGrace 停止后等最终结果的上限，超时就用最后一次的实时结果。
 */
class VoiceTranscriber(
    private val backend: SpeechBackend,
    private val scope: CoroutineScope,
    private val finishGrace: Duration = 1500.milliseconds,
) {
    enum class Phase {
        Idle,

        /** 正在请求权限。 */
        Authorizing,

        /** 录音中（`partial` 实时更新）。 */
        Recording,

        /** 已停止录音，等最终结果。 */
        Finishing,
    }

    data class Alert(val message: String, val canOpenSettings: Boolean)

    var phase by mutableStateOf(Phase.Idle)
        private set

    /** 录音中实时识别的文字（尚未写进草稿）。 */
    var partial by mutableStateOf("")
        private set
    var alert: Alert? by mutableStateOf(null)

    val isActive: Boolean get() = phase != Phase.Idle

    private var onCommit: ((String) -> Unit)? = null

    /** 每次开始 +1；迟到的旧事件 / 超时直接丢弃。 */
    private var generation = 0

    /** 麦克风按钮：空闲 → 开始；录音中 → 停止；请求权限 / 收尾中忽略。 */
    fun toggle(onCommit: (String) -> Unit) {
        when (phase) {
            Phase.Idle -> scope.launch { start(onCommit) }
            Phase.Recording -> stop()
            Phase.Authorizing, Phase.Finishing -> Unit
        }
    }

    suspend fun start(onCommit: (String) -> Unit) {
        if (phase != Phase.Idle) return
        generation += 1
        val gen = generation
        phase = Phase.Authorizing
        partial = ""
        val auth = backend.authorize()
        if (gen != generation || phase != Phase.Authorizing) return // 期间被 cancel
        auth.message?.let { message ->
            phase = Phase.Idle
            alert = Alert(message, auth.canOpenSettings)
            return
        }
        this.onCommit = onCommit
        try {
            backend.start { event -> handle(event, gen) }
            phase = Phase.Recording
        } catch (e: Exception) {
            backend.cancel()
            this.onCommit = null
            phase = Phase.Idle
            alert = Alert("无法开始录音：${e.message ?: e.javaClass.simpleName}", canOpenSettings = false)
        }
    }

    /** 停止录音并等最终结果（最多 `finishGrace`），之后把文字交给 `onCommit`。 */
    fun stop() {
        if (phase != Phase.Recording) return
        phase = Phase.Finishing
        backend.finish()
        val gen = generation
        scope.launch {
            delay(finishGrace)
            if (gen == generation && phase == Phase.Finishing) complete(partial)
        }
    }

    /** 立即结束（页面消失 / 切后台）：已识别的实时文字照样写进草稿，不丢。 */
    fun cancel() {
        when (phase) {
            Phase.Idle -> return
            Phase.Authorizing -> {
                generation += 1
                phase = Phase.Idle
            }
            Phase.Recording, Phase.Finishing -> complete(partial)
        }
    }

    private fun handle(event: SpeechEvent, gen: Int) {
        if (gen != generation || (phase != Phase.Recording && phase != Phase.Finishing)) return
        when (event) {
            is SpeechEvent.Partial -> partial = event.text
            is SpeechEvent.Final -> complete(event.text.ifEmpty { partial })
            SpeechEvent.Ended -> complete(partial)
            is SpeechEvent.Failed -> {
                complete(partial)
                alert = Alert(event.message, canOpenSettings = false)
            }
        }
    }

    /** 收尾：释放后端、提交文字、回空闲。只会执行一次（generation 前移让迟到事件失效）。 */
    private fun complete(text: String) {
        generation += 1
        backend.cancel()
        val commit = onCommit
        onCommit = null
        partial = ""
        phase = Phase.Idle
        val trimmed = text.trim()
        if (trimmed.isNotEmpty()) commit?.invoke(trimmed)
    }
}

/** 识别文字并入草稿：追加在末尾（不覆盖已有内容）；中英文交界才补空格。 */
object VoiceDraft {
    fun append(text: String, draft: String): String {
        val piece = text.trim()
        if (piece.isEmpty()) return draft
        if (draft.isEmpty()) return draft + piece
        val last = draft.codePointBefore(draft.length)
        val first = piece.codePointAt(0)
        if (Character.isWhitespace(last) || isCJK(last) || isCJK(first) || isClosingPunctuation(first)) return draft + piece
        return "$draft $piece"
    }

    private fun isCJK(codePoint: Int): Boolean = codePoint in 0x3000..0x303F || codePoint in 0x3040..0x30FF ||
        codePoint in 0x3400..0x4DBF || codePoint in 0x4E00..0x9FFF || codePoint in 0xF900..0xFAFF || codePoint in 0xFF00..0xFFEF

    private fun isClosingPunctuation(codePoint: Int): Boolean = codePoint < 0x80 && codePoint.toChar() in ".,!?;:)"
}

/** Android `SpeechRecognizer.ERROR_*` → 事件（常量照抄数值，这里不 import `android.*`，便于 JVM 单测）。 */
object SpeechRecognizerErrors {
    const val ERROR_NETWORK_TIMEOUT = 1
    const val ERROR_NETWORK = 2
    const val ERROR_AUDIO = 3
    const val ERROR_SERVER = 4
    const val ERROR_CLIENT = 5
    const val ERROR_SPEECH_TIMEOUT = 6
    const val ERROR_NO_MATCH = 7
    const val ERROR_RECOGNIZER_BUSY = 8
    const val ERROR_INSUFFICIENT_PERMISSIONS = 9
    const val ERROR_TOO_MANY_REQUESTS = 10
    const val ERROR_SERVER_DISCONNECTED = 11
    const val ERROR_LANGUAGE_NOT_SUPPORTED = 12
    const val ERROR_LANGUAGE_UNAVAILABLE = 13

    /** 没听到说话 / 被取消 → 安静结束；其余给出原因。 */
    fun event(code: Int): SpeechEvent = when (code) {
        ERROR_SPEECH_TIMEOUT, ERROR_NO_MATCH, ERROR_CLIENT -> SpeechEvent.Ended
        ERROR_NETWORK, ERROR_NETWORK_TIMEOUT -> SpeechEvent.Failed("语音识别出错：网络不可用（系统语音识别可能需要联网）")
        ERROR_AUDIO -> SpeechEvent.Failed("语音识别出错：录音失败")
        ERROR_SERVER, ERROR_SERVER_DISCONNECTED -> SpeechEvent.Failed("语音识别出错：识别服务异常")
        ERROR_RECOGNIZER_BUSY, ERROR_TOO_MANY_REQUESTS -> SpeechEvent.Failed("语音识别出错：识别服务正忙，请稍后再试")
        ERROR_INSUFFICIENT_PERMISSIONS -> SpeechEvent.Failed("语音识别出错：没有麦克风权限")
        ERROR_LANGUAGE_NOT_SUPPORTED, ERROR_LANGUAGE_UNAVAILABLE -> SpeechEvent.Failed("语音识别出错：当前语言不可用")
        else -> SpeechEvent.Failed("语音识别出错（代码 $code）")
    }
}
