package com.ccpanes.chat

import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlin.test.fail
import kotlin.time.Duration
import kotlin.time.Duration.Companion.milliseconds
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay

/** 输入框：模式并入模型选择器（胶囊文字 / 友好模式名）+ 语音转录状态机与草稿合并。 */
class ComposerSessionPickerTests {
    private val modes = listOf(
        AcpChoice("default", "Default"), AcpChoice("acceptEdits", "Accept Edits"), AcpChoice("plan", "Plan"),
        AcpChoice("bypassPermissions", "Bypass"), AcpChoice("custom", "自定义模式"), AcpChoice("bare", ""),
    )

    private fun snapshot(fields: Map<String, Any?>): AcpChatSnapshot =
        AcpChatSnapshot(jsonOf(mapOf("chatId" to "c", "engineId" to "claude", "phase" to "ready") + fields))

    private val models = mapOf(
        "currentModelId" to "opus",
        "availableModels" to listOf(mapOf("modelId" to "opus", "name" to "Opus 4"), mapOf("modelId" to "sonnet", "name" to "Sonnet 4")),
    )

    private fun modesJSON(current: String?): Map<String, Any?> {
        val out = mutableMapOf<String, Any?>(
            "availableModes" to listOf(
                mapOf("id" to "default", "name" to "Default"), mapOf("id" to "acceptEdits", "name" to "Accept Edits"),
                mapOf("id" to "plan", "name" to "Plan"), mapOf("id" to "bypassPermissions", "name" to "Bypass"),
                mapOf("id" to "custom", "name" to "自定义模式"),
            ),
        )
        if (current != null) out["currentModeId"] = current
        return out
    }

    @Test
    fun knownClaudeModesMapToChinese() {
        assertEquals("默认权限", ComposerSessionPicker.modeName("default", modes))
        assertEquals("自动接受编辑", ComposerSessionPicker.modeName("acceptEdits", modes))
        assertEquals("计划模式", ComposerSessionPicker.modeName("plan", modes))
        assertEquals("跳过权限确认", ComposerSessionPicker.modeName("bypassPermissions", modes))
    }

    @Test
    fun unknownModeFallsBackToNameThenId() {
        assertEquals("自定义模式", ComposerSessionPicker.modeName("custom", modes))
        assertEquals("bare", ComposerSessionPicker.modeName("bare", modes), "name 为空 → id")
        assertEquals("missing", ComposerSessionPicker.modeName("missing", modes), "不在列表 → id")
    }

    @Test
    fun pickerLabelCombinesModelAndFriendlyMode() {
        val controls = ChatSessionControls.from(snapshot(mapOf("models" to models, "modes" to modesJSON("default"))))
        assertEquals("Opus 4 · 默认权限", controls.pickerLabel)
        assertEquals("Opus 4", controls.modelLabel, "模型档位文字不变")
        assertEquals("权限模式", controls.mode?.title)
        assertEquals(listOf("默认权限", "自动接受编辑", "计划模式", "跳过权限确认", "自定义模式"), controls.mode?.choices?.map { it.name })
        assertEquals(
            listOf("default", "acceptEdits", "plan", "bypassPermissions", "custom"), controls.mode?.choices?.map { it.id },
            "id 不变，切换仍走 setMode",
        )
        val plan = ChatSessionControls.from(snapshot(mapOf("models" to models, "modes" to modesJSON("custom"))))
        assertEquals("Opus 4 · 自定义模式", plan.pickerLabel)
    }

    @Test
    fun pickerLabelWithEffort() {
        val controls = ChatSessionControls.from(
            snapshot(
                mapOf(
                    "models" to models, "modes" to modesJSON("plan"),
                    "configOptions" to listOf(
                        mapOf(
                            "id" to "thinking", "category" to "thought_level", "type" to "select", "currentValue" to "high",
                            "options" to listOf(mapOf("value" to "low", "name" to "低"), mapOf("value" to "high", "name" to "高")),
                        ),
                    ),
                ),
            ),
        )
        assertEquals("Opus 4 · 高 · 计划模式", controls.pickerLabel)
    }

    @Test
    fun onlyOneListShowsOnlyThatPart() {
        val modelOnly = ChatSessionControls.from(snapshot(mapOf("models" to models)))
        assertEquals("Opus 4", modelOnly.pickerLabel)
        assertNull(modelOnly.mode)
        val modeOnly = ChatSessionControls.from(snapshot(mapOf("modes" to modesJSON("acceptEdits"))))
        assertEquals("自动接受编辑", modeOnly.pickerLabel)
        assertNull(modeOnly.model)
        assertTrue(modeOnly.hasPicker, "只有模式时也显示合并选择器")
        assertEquals(listOf(ChatToolbarFold.Full, ChatToolbarFold.AllFolded), ChatToolbarFold.candidates(modeOnly))
        assertFalse(ChatSessionControls.from(null).hasPicker)
        assertNull(ChatSessionControls.from(null).pickerLabel)
    }

    @Test
    fun configOptionModeAlsoFriendly() {
        val controls = ChatSessionControls.from(
            snapshot(
                mapOf(
                    "configOptions" to listOf(
                        mapOf(
                            "id" to "mode", "name" to "Mode", "category" to "mode", "type" to "select", "currentValue" to "default",
                            "options" to listOf(mapOf("value" to "default", "name" to "Default"), mapOf("value" to "auto", "name" to "Auto")),
                        ),
                    ),
                ),
            ),
        )
        assertEquals(ChatPickerGroup.Target.Config("mode"), controls.mode?.target)
        assertEquals("权限模式", controls.mode?.title)
        assertEquals(listOf("默认权限", "Auto"), controls.mode?.choices?.map { it.name })
        assertEquals("默认权限", controls.pickerLabel)
    }

    @Test
    fun mockSnapshotLabel() {
        val controls = ChatSessionControls.from(AcpChatSnapshot(MockAcpScript.state("c1", "claude", "/tmp", "idle")))
        assertTrue(controls.pickerLabel?.startsWith("Opus") == true)
        assertTrue(controls.pickerLabel?.endsWith("默认权限") == true, controls.pickerLabel ?: "null")
    }
}

class VoiceDraftTests {
    @Test
    fun appendToEmptyDraft() {
        assertEquals("帮我看下这个报错", VoiceDraft.append("  帮我看下这个报错 ", ""))
    }

    @Test
    fun appendKeepsExistingTextAndSpacing() {
        assertEquals("先修复编译再跑一下测试", VoiceDraft.append("再跑一下测试", "先修复编译"), "中文不补空格")
        assertEquals("please run tests", VoiceDraft.append("run tests", "please"), "英文补空格")
        assertEquals("please\nrun", VoiceDraft.append("run", "please\n"))
        assertEquals("fix中文", VoiceDraft.append("中文", "fix"))
        assertEquals("原样", VoiceDraft.append("   ", "原样"), "空识别不改草稿")
    }
}

private class FakeSpeechBackend : SpeechBackend {
    var authorization = SpeechAuthorization.Granted
    var startError: Exception? = null
    private var onEvent: ((SpeechEvent) -> Unit)? = null
    var startCount = 0
        private set
    var finishCount = 0
        private set
    var cancelCount = 0
        private set

    override suspend fun authorize(): SpeechAuthorization = authorization

    override fun start(onEvent: (SpeechEvent) -> Unit) {
        startError?.let { throw it }
        startCount += 1
        this.onEvent = onEvent
    }

    override fun finish() {
        finishCount += 1
    }

    override fun cancel() {
        cancelCount += 1
    }

    fun emit(event: SpeechEvent) {
        onEvent?.invoke(event)
    }
}

class VoiceTranscriberTests {
    private fun make(backend: FakeSpeechBackend, scope: CoroutineScope, grace: Duration = 5.seconds) =
        VoiceTranscriber(backend, scope, finishGrace = grace)

    @Test
    fun startStopCommitsFinalText() = sessionTest { scope ->
        val backend = FakeSpeechBackend()
        val voice = make(backend, scope)
        val committed = mutableListOf<String>()
        voice.start { committed += it }
        assertEquals(VoiceTranscriber.Phase.Recording, voice.phase)
        backend.emit(SpeechEvent.Partial("你好"))
        assertEquals("你好", voice.partial)
        assertTrue(committed.isEmpty(), "录音中不写草稿")
        voice.stop()
        assertEquals(VoiceTranscriber.Phase.Finishing, voice.phase)
        assertEquals(1, backend.finishCount)
        backend.emit(SpeechEvent.Final("你好世界"))
        assertEquals(VoiceTranscriber.Phase.Idle, voice.phase)
        assertEquals(listOf("你好世界"), committed)
        backend.emit(SpeechEvent.Final("迟到"))
        assertEquals(listOf("你好世界"), committed, "收尾后迟到事件丢弃")
        assertTrue(backend.cancelCount >= 1, "收尾释放后端")
    }

    @Test
    fun stopWithoutFinalFallsBackToPartialAfterGrace() = sessionTest { scope ->
        val backend = FakeSpeechBackend()
        val voice = make(backend, scope, grace = 50.milliseconds)
        val committed = mutableListOf<String>()
        voice.start { committed += it }
        backend.emit(SpeechEvent.Partial("部分结果"))
        voice.stop()
        delay(300)
        assertEquals(VoiceTranscriber.Phase.Idle, voice.phase)
        assertEquals(listOf("部分结果"), committed)
    }

    @Test
    fun permissionDeniedShowsAlert() = sessionTest { scope ->
        val backend = FakeSpeechBackend()
        backend.authorization = SpeechAuthorization.MicDenied
        val voice = make(backend, scope)
        voice.start { fail("不应提交") }
        assertEquals(VoiceTranscriber.Phase.Idle, voice.phase)
        assertEquals(0, backend.startCount)
        assertEquals(true, voice.alert?.canOpenSettings)
        assertTrue(voice.alert?.message?.contains("麦克风") == true)

        backend.authorization = SpeechAuthorization.Restricted
        voice.alert = null
        voice.start { }
        assertEquals(false, voice.alert?.canOpenSettings)
    }

    @Test
    fun startFailureShowsAlertAndResets() = sessionTest { scope ->
        val backend = FakeSpeechBackend()
        backend.startError = SpeechBackendError.NoMicrophone()
        val voice = make(backend, scope)
        voice.start { }
        assertEquals(VoiceTranscriber.Phase.Idle, voice.phase)
        assertEquals("无法开始录音：没有可用的麦克风输入", voice.alert?.message)
    }

    @Test
    fun cancelCommitsPartialImmediately() = sessionTest { scope ->
        val backend = FakeSpeechBackend()
        val voice = make(backend, scope)
        val committed = mutableListOf<String>()
        voice.start { committed += it }
        backend.emit(SpeechEvent.Partial("离开页面前说的"))
        voice.cancel()
        assertEquals(VoiceTranscriber.Phase.Idle, voice.phase)
        assertEquals(listOf("离开页面前说的"), committed)
        voice.cancel()
        assertEquals(1, committed.size, "幂等")
    }

    @Test
    fun quietEndAndFailure() = sessionTest { scope ->
        val backend = FakeSpeechBackend()
        val voice = make(backend, scope)
        val committed = mutableListOf<String>()
        voice.start { committed += it }
        backend.emit(SpeechEvent.Ended)
        assertEquals(VoiceTranscriber.Phase.Idle, voice.phase)
        assertTrue(committed.isEmpty(), "没听到说话：不提交、不提示")
        assertNull(voice.alert)

        voice.start { committed += it }
        backend.emit(SpeechEvent.Partial("说到一半"))
        backend.emit(SpeechEvent.Failed("语音识别出错"))
        assertEquals(listOf("说到一半"), committed, "出错前的实时文字保留")
        assertEquals("语音识别出错", voice.alert?.message)
    }

    @Test
    fun toggleStartsAndStops() = sessionTest { scope ->
        val backend = FakeSpeechBackend()
        val voice = make(backend, scope)
        val committed = mutableListOf<String>()
        voice.toggle { committed += it }
        waitUntil { voice.phase == VoiceTranscriber.Phase.Recording }
        backend.emit(SpeechEvent.Partial("好"))
        voice.toggle { committed += it }
        assertEquals(VoiceTranscriber.Phase.Finishing, voice.phase)
        backend.emit(SpeechEvent.Final("好的"))
        assertEquals(listOf("好的"), committed)
        assertNotNull(voice)
    }

    @Test
    fun errorMapping() {
        assertEquals(SpeechEvent.Ended, SpeechRecognizerErrors.event(SpeechRecognizerErrors.ERROR_NO_MATCH))
        assertEquals(SpeechEvent.Ended, SpeechRecognizerErrors.event(SpeechRecognizerErrors.ERROR_SPEECH_TIMEOUT))
        assertTrue(SpeechRecognizerErrors.event(SpeechRecognizerErrors.ERROR_NETWORK) is SpeechEvent.Failed, "其余错误应提示")
        assertTrue(SpeechRecognizerErrors.event(999) is SpeechEvent.Failed)
    }
}
