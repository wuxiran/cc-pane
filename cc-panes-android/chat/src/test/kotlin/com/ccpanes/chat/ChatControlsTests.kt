package com.ccpanes.chat

import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** 输入区会话控件派生（对齐桌面 ChatSessionControls）+ 工具条折叠 + 回合排版。 */
class ChatControlsTests {
    private fun snapshot(fields: Map<String, Any?>): AcpChatSnapshot =
        AcpChatSnapshot(jsonOf(mapOf("chatId" to "c", "engineId" to "claude", "phase" to "ready") + fields))

    @Test
    fun legacyModesModelsWithDescriptionsAndEffort() {
        val controls = ChatSessionControls.from(
            snapshot(
                mapOf(
                    "modes" to mapOf(
                        "currentModeId" to "default",
                        "availableModes" to listOf(
                            mapOf("id" to "default", "name" to "Default", "description" to "每次编辑都询问"),
                            mapOf("id" to "plan", "name" to "Plan"),
                        ),
                    ),
                    "models" to mapOf(
                        "currentModelId" to "opus",
                        "availableModels" to listOf(
                            mapOf("modelId" to "opus", "name" to "Opus", "description" to "最强"),
                            mapOf("modelId" to "sonnet", "name" to "Sonnet"),
                        ),
                    ),
                    "configOptions" to listOf(
                        mapOf(
                            "id" to "model", "category" to "model", "type" to "select", "currentValue" to "opus",
                            "options" to listOf(mapOf("value" to "opus"), mapOf("value" to "sonnet")),
                        ),
                        mapOf(
                            "id" to "thinking", "name" to "Thinking", "category" to "thought_level", "type" to "select",
                            "currentValue" to "high",
                            "options" to listOf(
                                mapOf("value" to "low", "name" to "低"),
                                mapOf("value" to "high", "name" to "高", "description" to "更慢更准"),
                            ),
                        ),
                        mapOf(
                            "id" to "sandbox", "name" to "沙箱", "type" to "select", "currentValue" to "on",
                            "options" to listOf(mapOf("value" to "on", "name" to "开"), mapOf("value" to "off", "name" to "关")),
                        ),
                    ),
                ),
            ),
        )
        assertEquals(ChatPickerGroup.Target.Mode, controls.mode?.target)
        assertEquals("每次编辑都询问", controls.mode?.choices?.first()?.description)
        assertEquals(ChatPickerGroup.Target.Model, controls.model?.target, "legacy models 优先，config model 不重复出现")
        assertEquals("最强", controls.model?.choices?.first()?.description)
        assertEquals(ChatPickerGroup.Target.Config("thinking"), controls.effort?.target)
        assertEquals("思维深度", controls.effort?.title)
        assertEquals("更慢更准", controls.effort?.choices?.last()?.description)
        assertEquals(listOf("config:sandbox"), controls.extras.map { it.id })
        assertEquals("Opus · 高", controls.modelLabel)
    }

    @Test
    fun configOnlyModeAndModel() {
        val controls = ChatSessionControls.from(
            snapshot(
                mapOf(
                    "configOptions" to listOf(
                        mapOf(
                            "id" to "mode", "name" to "Mode", "category" to "mode", "type" to "select", "currentValue" to "ask",
                            "options" to listOf(mapOf("value" to "ask", "name" to "Ask"), mapOf("value" to "auto", "name" to "Auto")),
                        ),
                        mapOf(
                            "id" to "model", "name" to "Model", "category" to "model", "type" to "select", "currentValue" to "m1",
                            "options" to listOf(mapOf("value" to "m1", "name" to "M1")),
                        ),
                    ),
                ),
            ),
        )
        assertEquals(ChatPickerGroup.Target.Config("mode"), controls.mode?.target)
        assertEquals(ChatPickerGroup.Target.Config("model"), controls.model?.target)
        assertNull(controls.effort)
        assertTrue(controls.extras.isEmpty())
        assertTrue(ChatSessionControls.from(null).isEmpty)
    }

    @Test
    fun toolbarFoldCandidatesNeverTruncate() {
        val group = ChatPickerGroup(ChatPickerGroup.Target.Config("x"), "X", "gear", "a", listOf(ChatPickerChoice("a", "A")))
        val model = ChatPickerGroup(ChatPickerGroup.Target.Model, "模型", "cpu", "a", listOf(ChatPickerChoice("a", "A")))
        val both = ChatSessionControls(model = model, extras = listOf(group))
        assertEquals(
            listOf(ChatToolbarFold.Full, ChatToolbarFold.ExtrasFolded, ChatToolbarFold.AllFolded),
            ChatToolbarFold.candidates(both),
        )
        assertEquals(listOf("config:x"), ChatToolbarFold.ExtrasFolded.overflowGroups(both).map { it.id })
        assertEquals(listOf("model", "config:x"), ChatToolbarFold.AllFolded.overflowGroups(both).map { it.id })
        assertEquals(
            listOf(ChatToolbarFold.Full, ChatToolbarFold.AllFolded),
            ChatToolbarFold.candidates(ChatSessionControls(model = model)),
        )
        assertEquals(emptyList(), ChatToolbarFold.candidates(ChatSessionControls()))
    }

    @Test
    fun turnLayoutSpacingAndReplyMeta() {
        val items = listOf(
            ChatItem("u1", ChatItemKind.User("hi")),
            ChatItem("t1", ChatItemKind.Thought("…", done = true)),
            ChatItem("a1", ChatItemKind.Assistant("第一段")),
            ChatItem("a2", ChatItemKind.Assistant("第二段")),
            ChatItem("u2", ChatItemKind.User("again")),
            ChatItem("a3", ChatItemKind.Assistant("回复")),
        )
        val groups = ChatRowGroup.build(items)
        val metrics = ChatMetrics(narrow = false)
        val layout = ChatTurnLayout(groups, generating = false)
        assertEquals(26f, layout.spacing(before = 1, metrics = metrics), "用户回合之后 = 回合间距")
        assertEquals(16f, layout.spacing(before = 2, metrics = metrics), "回合内块间距")
        assertEquals(50f, layout.spacing(before = 4, metrics = metrics), "用户回合额外 +24")
        assertNull(layout.replyEnding(2))
        assertEquals("第一段\n\n第二段", layout.replyEnding(3))
        assertEquals("回复", layout.replyEnding(5))
        assertNull(ChatTurnLayout(groups, generating = true).replyEnding(5), "生成中的回合不挂 meta")
        val thinking = ChatRowGroup.build(listOf(ChatItem("t", ChatItemKind.Thought("x", done = false))))
        assertFalse(ChatTurnLayout(thinking, generating = true).showsGenerating)
    }

    @Test
    fun consecutiveToolCallsGroupByParent() {
        fun tool(id: String, parent: String? = null) =
            ChatItem(id, ChatItemKind.ToolCall(AcpToolCall(toolCallId = id)), parentToolCallId = parent)
        val groups = ChatRowGroup.build(
            listOf(tool("a"), tool("b"), tool("c", parent = "task"), ChatItem("x", ChatItemKind.Assistant("x")), tool("d")),
        )
        assertEquals(listOf("tools:a", "tools:c", "x", "tools:d"), groups.map { it.id })
        assertEquals(2, (groups[0] as ChatRowGroup.Tools).items.size)
        assertEquals("task", groups[1].parentToolCallId)
    }

    @Test
    fun metricsBreakpointAndBaseName() {
        assertTrue(ChatMetrics.forWidth(390f).narrow)
        assertFalse(ChatMetrics.forWidth(900f).narrow)
        assertFalse(ChatMetrics.forWidth(0f).narrow, "未测量时按宽版")
        assertEquals("cc-pane", ChatPaths.baseName("/Users/dev/workspace/cc-pane/"))
        assertEquals("repo", ChatPaths.baseName("C:\\work\\repo"))
    }
}
