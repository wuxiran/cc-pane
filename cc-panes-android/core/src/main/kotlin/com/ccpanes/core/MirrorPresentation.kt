package com.ccpanes.core

// 「终端」tab 的纯展示逻辑（无 Compose 依赖，单测覆盖）：布局几何、会话相位、输出预览降噪、标题清理。

/** 布局分屏几何（缩略图 / 布局地图用）。pane 序号与 `collectPanels` 顺序一致（1-based）。 */
sealed interface LayoutShape {
    data class Pane(val ordinal: Int) : LayoutShape

    data class Split(
        val horizontal: Boolean,
        val children: List<LayoutShape>,
        val weights: List<Double>,
    ) : LayoutShape

    val paneCount: Int
        get() = when (this) {
            is Pane -> 1
            is Split -> children.sumOf { it.paneCount }
        }
}

/** PaneNode → LayoutShape；权重缺失或数量不符时等分。 */
fun layoutShape(node: PaneNode?): LayoutShape? {
    var counter = 0
    fun build(node: PaneNode?): LayoutShape? = when (node) {
        null -> null
        is PaneNode.Panel -> LayoutShape.Pane(++counter)
        is PaneNode.Split -> {
            val shapes = node.children.mapNotNull(::build)
            when {
                shapes.isEmpty() -> null
                shapes.size == 1 -> shapes[0]
                else -> {
                    val valid = node.sizes.size == shapes.size && node.sizes.all { it > 0 }
                    LayoutShape.Split(node.horizontal, shapes, if (valid) node.sizes else List(shapes.size) { 1.0 })
                }
            }
        }
    }
    return build(node)
}

/** 会话对用户而言的相位：等待输入 > 运行中 > 空闲 > 已退出（声明顺序即「紧急程度」，可直接比较）。 */
enum class SessionPhase(val label: String) {
    Exited("已退出"),
    Idle("空闲"),
    Running("运行中"),
    Waiting("等待输入"),
    ;

    companion object {
        fun of(status: String, exited: Boolean): SessionPhase = when {
            exited -> Exited
            status == "waitingInput" -> Waiting
            status == "idle" -> Idle
            status == "exited" -> Exited
            else -> Running // initializing / active / thinking / toolRunning / compacting
        }

        fun of(info: SessionInfo): SessionPhase = of(info.status, info.exited)
    }
}

/** 各相位计数（布局切换卡上的汇总）。 */
data class PhaseCounts(
    val waiting: Int = 0,
    val running: Int = 0,
    val idle: Int = 0,
    val exited: Int = 0,
) {
    constructor(phases: List<SessionPhase>) : this(
        waiting = phases.count { it == SessionPhase.Waiting },
        running = phases.count { it == SessionPhase.Running },
        idle = phases.count { it == SessionPhase.Idle },
        exited = phases.count { it == SessionPhase.Exited },
    )

    val total: Int get() = waiting + running + idle + exited

    /** 一行紧凑汇总：「4 会话 · 1 等待 · 3 运行」（0 项省略，紧急的在前）。 */
    val compactSummary: String
        get() = buildList {
            add("$total 会话")
            if (waiting > 0) add("$waiting 等待")
            if (running > 0) add("$running 运行")
            if (idle > 0) add("$idle 空闲")
            if (exited > 0) add("$exited 结束")
        }.joinToString(" · ")

    /** 最紧急的相位（无会话为 null）。 */
    val top: SessionPhase?
        get() = when {
            waiting > 0 -> SessionPhase.Waiting
            running > 0 -> SessionPhase.Running
            idle > 0 -> SessionPhase.Idle
            exited > 0 -> SessionPhase.Exited
            else -> null
        }
}

private val cliSuffix = Regex("""\s*\((claude|codex|gemini|grok|qwen|opencode|kimi|cursor|copilot)\)""", RegexOption.IGNORE_CASE)

/** 去掉 tab 标题里冗余的 CLI 后缀：「cc-pane (Claude)」→「cc-pane」（CLI 已由图标表达）。 */
fun cleanSessionTitle(title: String): String = title.replace(cliSuffix, "").trim().ifEmpty { title }

private val multiSpace = Regex("""\s{2,}""")

/**
 * 从终端最近 N 行里挑「有意义」的一段作预览：自底向上跳过 TUI 噪声（状态脚注、分隔线、空提示符、
 * 快捷键提示），取最后一段连续的有效行（最多 4 行）拼成一句。全是噪声返回 null。
 */
fun meaningfulPreview(lines: List<String>): String? {
    val block = ArrayDeque<String>()
    for (raw in lines.asReversed()) {
        val line = cleanPreviewLine(raw)
        if (line != null) {
            block.addFirst(line)
            if (block.size >= 4) break
        } else if (block.isNotEmpty()) {
            break // 一段结束
        }
    }
    if (block.isEmpty()) return null
    return block.joinToString(" ").replace(multiSpace, " ").ifEmpty { null }
}

private const val decorative = "─━═—-_│┃|╭╮╰╯┌┐└┘├┤>❯›\$%#·•⎿ "
private val previewPrefixes = listOf("⏺ ", "⎿ ", "※ recap:", "※ ", "✻ ", "✽ ", "✶ ", "✢ ", "· ", "❯ ")
private val recapHint = Regex("""\(turn( off recaps in /config\))?$""")

/** 噪声行返回 null；有效行返回去掉装饰前缀后的文本。 */
fun cleanPreviewLine(raw: String): String? {
    var line = raw.trim()
    if (line.isEmpty()) return null
    val lower = line.lowercase()
    if (previewNoise.any { it in lower }) return null
    // 纯框线 / 分隔线 / 孤立提示符
    if (line.all { it in decorative }) return null
    // 行首装饰：Claude 的 ⏺ / ※ recap: / ⎿；保留 ✻ 状态行的文字
    for (prefix in previewPrefixes) {
        if (line.startsWith(prefix)) line = line.drop(prefix.length).trim()
    }
    line = line.replace(recapHint, "").trim()
    return line.ifEmpty { null }
}

private val previewNoise = listOf(
    "bypass permissions", "shift+tab to cycle", "esc to interrupt", "? for shortcuts", "/clear to save",
    "ctrl+b to run in background", "ctrl+o to expand", "enter to confirm", "accept edits on",
    "plan mode on", "auto-accept", "recaps in /config)", "press up to edit queued",
    "ctrl+t to show todos", "context left until auto-compact", "⏵⏵",
)
