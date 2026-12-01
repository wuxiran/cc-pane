package com.ccpanes.chat

import kotlinx.serialization.json.JsonElement

/** tool_call / tool_call_update 的合并视图（按 toolCallId 就地更新）。 */
data class AcpToolCall(
    val toolCallId: String,
    val title: String? = null,
    val kind: String? = null,
    val status: String? = null,
    /** ACP ToolCallContent 数组：`content`（内嵌 ContentBlock）/ `diff` / `terminal`。 */
    val content: List<JsonElement> = emptyList(),
    val locations: List<String> = emptyList(),
    val rawInput: JsonElement? = null,
    val rawOutput: JsonElement? = null,
) {
    /** 按 ACP 语义合并：标量非空即覆盖；content / locations 整表替换（不是追加）。 */
    fun merge(update: JsonElement): AcpToolCall = copy(
        title = update["title"].string ?: title,
        kind = update["kind"].string ?: kind,
        status = update["status"].string ?: status,
        content = update["content"].array?.toList() ?: content,
        locations = update["locations"].array?.mapNotNull { loc ->
            val path = loc["path"].string ?: return@mapNotNull null
            loc["line"].int?.let { "$path:$it" } ?: path
        } ?: locations,
        rawInput = update["rawInput"].takeIf { !it.isNull } ?: rawInput,
        rawOutput = update["rawOutput"].takeIf { !it.isNull } ?: rawOutput,
    )

    val displayTitle: String
        get() = title?.takeIf { it.isNotEmpty() } ?: kind?.let(::kindLabel) ?: "工具调用"

    /** 卡片展开后显示的条目（纯文本化，供 UI 直接渲染）。 */
    val renderedContent: List<ToolContentPiece>
        get() = content.mapNotNull(ToolContentPiece::parse)

    companion object {
        fun kindLabel(kind: String): String = when (kind) {
            "read" -> "读取"
            "edit" -> "编辑"
            "delete" -> "删除"
            "move" -> "移动"
            "search" -> "搜索"
            "execute" -> "执行"
            "think" -> "思考"
            "fetch" -> "联网"
            "switch_mode" -> "切换模式"
            else -> "其他"
        }

        fun statusLabel(status: String?): String = when (status) {
            "pending", null -> "等待中"
            "in_progress" -> "进行中"
            "completed" -> "已完成"
            "failed" -> "失败"
            else -> status
        }
    }
}

/** 工具卡展开区的一段内容。 */
sealed interface ToolContentPiece {
    data class Text(val text: String) : ToolContentPiece
    data class Diff(val path: String, val oldText: String?, val newText: String) : ToolContentPiece
    data class Terminal(val id: String) : ToolContentPiece
    data class Unknown(val label: String) : ToolContentPiece

    companion object {
        fun parse(value: JsonElement): ToolContentPiece? = when (val type = value["type"].string) {
            "content" -> {
                val block = value["content"]
                block["text"].string?.let(::Text) ?: Unknown("[${block["type"].string ?: "content"}]")
            }
            "diff" -> Diff(
                path = value["path"].string ?: "",
                oldText = value["oldText"].string,
                newText = value["newText"].string ?: "",
            )
            "terminal" -> value["terminalId"].string?.let(::Terminal)
            null -> null
            else -> Unknown("[$type]")
        }

        /** 简易行级 diff 文本：旧内容逐行 `-`、新内容逐行 `+`（移动端只读预览，不做 LCS）。 */
        fun diffLines(old: String?, new: String): List<DiffLine> {
            val oldLines = old?.split("\n") ?: emptyList()
            val newLines = new.split("\n")
            var common = 0
            while (common < oldLines.size && common < newLines.size && oldLines[common] == newLines[common]) common += 1
            val lines = mutableListOf<DiffLine>()
            if (common > 0) lines += DiffLine(' ', "…（$common 行未变）")
            oldLines.drop(common).mapTo(lines) { DiffLine('-', it) }
            newLines.drop(common).mapTo(lines) { DiffLine('+', it) }
            return lines
        }
    }
}

data class DiffLine(val sign: Char, val text: String)

/** 客户端 `terminal/` 能力的输出快照（`terminal_output` 事件）。 */
data class AcpTerminalOutput(
    val terminalId: String,
    val output: String,
    val truncated: Boolean,
    val exitCode: Int? = null,
)

/** plan 条目。 */
data class AcpPlanEntry(
    val content: String,
    val priority: String? = null,
    val status: String? = null,
)
