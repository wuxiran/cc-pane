package com.ccpanes.chat

import kotlinx.serialization.json.JsonElement

/** mock 会话剧本：一轮逼真的 ACP 事件序列（与桌面实际收到的 payload 同形）。 */
object MockAcpScript {
    sealed interface Step {
        data class Emit(val delayMs: Int, val kind: String, val payload: JsonElement) : Step

        /** 等待审批回复（或 `resolveAfterSeconds` 秒后模拟「电脑端已处理」）。 */
        data class AwaitPermission(val requestKey: String) : Step
    }

    fun update(fields: Map<String, Any?>): JsonElement = jsonOf(mapOf("sessionId" to "mock-session", "update" to fields))

    fun state(
        chatId: String,
        engine: String,
        cwd: String,
        phase: String,
        config: Map<String, String> = emptyMap(),
    ): JsonElement = jsonOf(
        mapOf(
            "chatId" to chatId, "engineId" to engine, "cwd" to cwd, "phase" to phase,
            "acpSessionId" to "acp-$chatId", "protocolVersion" to 1,
            // mock：codex 演示「不支持图片」，其余引擎支持
            "agentCapabilities" to mapOf("promptCapabilities" to mapOf("image" to (engine != "codex"))),
            "modes" to mapOf(
                "currentModeId" to "default",
                "availableModes" to listOf(
                    mapOf("id" to "default", "name" to "默认"), mapOf("id" to "acceptEdits", "name" to "自动接受编辑"),
                    mapOf("id" to "plan", "name" to "计划模式"),
                ),
            ),
            "models" to mapOf(
                "currentModelId" to "opus",
                "availableModels" to listOf(
                    mapOf("modelId" to "opus", "name" to "Opus"), mapOf("modelId" to "sonnet", "name" to "Sonnet"),
                ),
            ),
            "configOptions" to listOf(
                mapOf(
                    "configId" to "model", "category" to "model", "type" to "select", "currentValue" to "opus",
                    "options" to listOf(mapOf("value" to "opus"), mapOf("value" to "sonnet")),
                ),
                mapOf(
                    "configId" to "thinking", "name" to "思考强度", "category" to "thought_level", "type" to "select",
                    "currentValue" to (config["thinking"] ?: "medium"),
                    "options" to listOf(
                        mapOf("value" to "low", "name" to "低"), mapOf("value" to "medium", "name" to "中"),
                        mapOf("value" to "high", "name" to "高"),
                    ),
                ),
            ),
        ),
    )

    /** `user_prompt` 事件 payload（§3.2）。 */
    fun userPrompt(text: String, promptId: String, origin: String, images: List<PromptImage> = emptyList()): JsonElement {
        val imageBlocks = images.map { mapOf("type" to "image", "mimeType" to it.mimeType, "data" to it.base64) }
        val textBlocks = if (text.isEmpty() && images.isNotEmpty()) emptyList() else listOf(mapOf("type" to "text", "text" to text))
        return jsonOf(mapOf("promptId" to promptId, "origin" to origin, "blocks" to imageBlocks + textBlocks))
    }

    /** 按字符数切片模拟 token 流。 */
    fun chunks(text: String, size: Int = 6): List<String> {
        val out = mutableListOf<String>()
        val current = StringBuilder()
        var count = 0
        var i = 0
        while (i < text.length) {
            val codePoint = text.codePointAt(i)
            current.appendCodePoint(codePoint)
            i += Character.charCount(codePoint)
            count += 1
            if (count >= size) {
                out += current.toString()
                current.clear()
                count = 0
            }
        }
        if (current.isNotEmpty()) out += current.toString()
        return out
    }

    fun stream(text: String, variant: String, delayMs: Int): List<Step> = chunks(text).map { piece ->
        Step.Emit(delayMs, "update", update(mapOf("sessionUpdate" to variant, "content" to mapOf("type" to "text", "text" to piece))))
    }

    val answer = """
        好的，我先看了 `OutputSequencer` 的实现。`reset()` 会清空 `snapshotEnd` 与缓冲帧，但目前没有测试覆盖这条路径。

        ## 计划
        - 新增 `testResetClearsPending`：快照前缓冲两帧，reset 后再套快照，确认旧帧不会被冲刷
        - 顺手把断言改成 **逐帧** 比对

        ```swift
        func testResetClearsPending() {
            var s = OutputSequencer()
            _ = s.accept(.init(data: "old", endSeq: 3))
            s.reset()
            XCTAssertEqual(s.snapshotApplied(endSeq: 0), "")
        }
        ```

        下面写入测试文件。
    """.trimIndent()

    const val SUMMARY = "测试已通过 ✅ 新增 1 个用例，`OutputSequencerTests` 共 6 个全部绿。需要的话我可以再补一个 UTF-8 边界的用例。"

    /** 完整一轮：prompt → 思考 → 流式 Markdown → 工具调用待审批 → 审批 → 完成 → plan → 收尾。 */
    fun turn(chatId: String, engine: String, cwd: String, prompt: String, delay: Int): List<Step> {
        val key = "perm-$chatId-1"
        val edit = "tool-edit-1"
        val run = "tool-run-1"
        val testFile = "CCPanesTests/OutputSequencerTests.swift"
        val steps = mutableListOf<Step>(
            Step.Emit(0, "state", state(chatId, engine, cwd, "ready")),
            Step.Emit(delay * 3, "user_prompt", userPrompt(prompt, promptId = "desk-$chatId-1", origin = "desktop")),
            Step.Emit(delay, "state", state(chatId, engine, cwd, "generating")),
        )
        steps += stream(
            "用户想要一个覆盖 reset 路径的测试。先读 OutputSequencer.swift，确认 reset 清掉了哪些状态，再决定断言。",
            variant = "agent_thought_chunk", delayMs = delay,
        )
        steps += stream(answer, variant = "agent_message_chunk", delayMs = delay)
        steps += listOf(
            Step.Emit(
                delay * 4, "update",
                update(
                    mapOf(
                        "sessionUpdate" to "tool_call", "toolCallId" to edit, "title" to "编辑 OutputSequencerTests.swift",
                        "kind" to "edit", "status" to "pending",
                        "locations" to listOf(mapOf("path" to testFile, "line" to 52)),
                        "content" to listOf(
                            mapOf(
                                "type" to "diff", "path" to testFile, "oldText" to "    }\n}",
                                "newText" to "    }\n\n    func testResetClearsPending() {\n        var s = OutputSequencer()\n        s.reset()\n    }\n}",
                            ),
                        ),
                    ),
                ),
            ),
            Step.Emit(
                delay * 2, "permission_request",
                jsonOf(
                    mapOf(
                        "requestKey" to key,
                        "params" to mapOf(
                            "sessionId" to "mock-session",
                            "toolCall" to mapOf(
                                "toolCallId" to edit, "title" to "编辑 OutputSequencerTests.swift", "kind" to "edit",
                                "locations" to listOf(mapOf("path" to testFile)),
                            ),
                            "options" to listOf(
                                mapOf("optionId" to "allow", "name" to "允许", "kind" to "allow_once"),
                                mapOf("optionId" to "always", "name" to "始终允许", "kind" to "allow_always"),
                                mapOf("optionId" to "reject", "name" to "拒绝", "kind" to "reject_once"),
                            ),
                        ),
                    ),
                ),
            ),
            Step.AwaitPermission(key),
            Step.Emit(
                delay * 3, "update",
                update(mapOf("sessionUpdate" to "tool_call_update", "toolCallId" to edit, "status" to "completed")),
            ),
            Step.Emit(
                delay * 3, "update",
                update(
                    mapOf(
                        "sessionUpdate" to "tool_call", "toolCallId" to run,
                        "title" to "xcodebuild test -only-testing OutputSequencerTests",
                        "kind" to "execute", "status" to "in_progress", "rawInput" to mapOf("command" to "xcodebuild test"),
                    ),
                ),
            ),
            Step.Emit(
                delay * 8, "update",
                update(
                    mapOf(
                        "sessionUpdate" to "tool_call_update", "toolCallId" to run, "status" to "completed",
                        "content" to listOf(
                            mapOf(
                                "type" to "content",
                                "content" to mapOf(
                                    "type" to "text",
                                    "text" to "Test Suite 'OutputSequencerTests' passed.\n Executed 6 tests, with 0 failures",
                                ),
                            ),
                        ),
                    ),
                ),
            ),
            Step.Emit(
                delay * 2, "update",
                update(
                    mapOf(
                        "sessionUpdate" to "plan",
                        "entries" to listOf(
                            mapOf("content" to "阅读 OutputSequencer.reset 实现", "priority" to "high", "status" to "completed"),
                            mapOf("content" to "新增 testResetClearsPending", "priority" to "high", "status" to "completed"),
                            mapOf("content" to "补 UTF-8 边界用例", "priority" to "low", "status" to "pending"),
                        ),
                    ),
                ),
            ),
        )
        steps += stream(SUMMARY, variant = "agent_message_chunk", delayMs = delay)
        steps += listOf(
            Step.Emit(delay, "update", update(mapOf("sessionUpdate" to "usage_update", "used" to 48_200, "size" to 200_000))),
            Step.Emit(delay, "turn_ended", jsonOf(mapOf("stopReason" to "end_turn"))),
            Step.Emit(0, "state", state(chatId, engine, cwd, "ready")),
        )
        return steps
    }

    /** 用户在 mock 对话里发的新消息：`user_prompt` 回显（同 promptId，客户端据此去重）+ 简短回复。 */
    fun reply(
        chatId: String,
        engine: String,
        cwd: String,
        prompt: String,
        images: List<PromptImage> = emptyList(),
        promptId: String,
        config: Map<String, String> = emptyMap(),
    ): List<Step> {
        val steps = mutableListOf<Step>(
            Step.Emit(0, "user_prompt", userPrompt(prompt, promptId = promptId, origin = "mobile", images = images)),
            Step.Emit(0, "state", state(chatId, engine, cwd, "generating", config)),
        )
        val echo = if (images.isEmpty()) prompt else "${images.size} 张图片" + if (prompt.isEmpty()) "" else " + $prompt"
        steps += stream("收到：「$echo」。这是 mock 模式下的演示回复，没有连接真实 agent。", variant = "agent_message_chunk", delayMs = 40)
        steps += listOf(
            Step.Emit(50, "turn_ended", jsonOf(mapOf("stopReason" to "end_turn"))),
            Step.Emit(0, "state", state(chatId, engine, cwd, "ready", config)),
        )
        return steps
    }
}
