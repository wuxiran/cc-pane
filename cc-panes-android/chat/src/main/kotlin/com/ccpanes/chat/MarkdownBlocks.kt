package com.ccpanes.chat

/**
 * 轻量 Markdown 分块：围栏代码块单独成块（等宽渲染），标题/列表/引用/段落按行归类；
 * 行内样式（粗体、`code`、链接）交给 [MarkdownInline]。
 * 流式输出时未闭合的围栏按代码块处理（与桌面渲染一致，避免闪烁成正文）。
 */
sealed interface MarkdownBlock {
    data class Heading(val level: Int, val text: String) : MarkdownBlock
    data class Paragraph(val text: String) : MarkdownBlock
    data class Bullet(val text: String, val ordered: String? = null) : MarkdownBlock
    data class Quote(val text: String) : MarkdownBlock
    data class Code(val language: String?, val text: String) : MarkdownBlock
    data object Rule : MarkdownBlock
}

object MarkdownParser {
    fun parse(source: String): List<MarkdownBlock> {
        val blocks = mutableListOf<MarkdownBlock>()
        val paragraph = mutableListOf<String>()
        var codeLanguage: String? = null
        var codeLines: MutableList<String>? = null

        fun flushParagraph() {
            if (paragraph.isNotEmpty()) blocks += MarkdownBlock.Paragraph(paragraph.joinToString("\n"))
            paragraph.clear()
        }

        for (line in source.split("\n")) {
            val trimmed = line.trim(' ', '\t')
            val open = codeLines
            if (open != null) {
                if (trimmed.startsWith("```")) {
                    blocks += MarkdownBlock.Code(codeLanguage, open.joinToString("\n"))
                    codeLines = null
                } else {
                    open += line
                }
                continue
            }
            if (trimmed.startsWith("```")) {
                flushParagraph()
                codeLanguage = trimmed.drop(3).trim(' ', '\t').ifEmpty { null }
                codeLines = mutableListOf()
                continue
            }
            val block = lineBlock(trimmed)
            when {
                block != null -> {
                    flushParagraph()
                    blocks += block
                }
                trimmed.isEmpty() -> flushParagraph()
                else -> paragraph += line
            }
        }
        flushParagraph()
        codeLines?.let { blocks += MarkdownBlock.Code(codeLanguage, it.joinToString("\n")) }
        return blocks
    }

    /** 单行即成块的结构（标题、列表、引用、分隔线）；普通行返回 null。 */
    private fun lineBlock(line: String): MarkdownBlock? {
        if (line == "---" || line == "***") return MarkdownBlock.Rule
        if (line.startsWith("#")) {
            val level = line.takeWhile { it == '#' }.length
            val rest = line.drop(level)
            if (level <= 6 && rest.startsWith(" ")) return MarkdownBlock.Heading(level, rest.trim(' ', '\t'))
        }
        for (marker in listOf("- ", "* ", "+ ")) {
            if (line.startsWith(marker)) return MarkdownBlock.Bullet(line.drop(2))
        }
        val dot = line.indexOf('.')
        if (dot > 0 && line.substring(0, dot).all(Char::isDigit) && line.startsWith(" ", dot + 1)) {
            return MarkdownBlock.Bullet(line.substring(dot + 2), ordered = line.substring(0, dot))
        }
        if (line.startsWith("> ")) return MarkdownBlock.Quote(line.drop(2))
        return null
    }
}

/** 行内 Markdown 的一段：同一组样式的连续文字。 */
data class MarkdownSpan(
    val text: String,
    val bold: Boolean = false,
    val italic: Boolean = false,
    val code: Boolean = false,
    val strike: Boolean = false,
    val link: String? = null,
)

/**
 * 行内 Markdown → 样式段（iOS 用 `AttributedString(markdown:)`，Android 没有等价物，这里自己切）：
 * `code`、粗体（两个星号 / 两个下划线）、斜体（单个）、删除线、`[文字](地址)`、反斜杠转义。保留空白与换行；
 * 没闭合的标记按原文输出（流式中途的半截语法很常见）。纯函数，界面再转成带样式的文字。
 */
object MarkdownInline {
    fun parse(text: String): List<MarkdownSpan> {
        val out = mutableListOf<MarkdownSpan>()
        parse(text, MarkdownSpan(""), out)
        return merge(out)
    }

    /** 去掉标记后的纯文字（复制 / 无障碍用）。 */
    fun plainText(text: String): String = parse(text).joinToString("") { it.text }

    private fun parse(text: String, style: MarkdownSpan, out: MutableList<MarkdownSpan>) {
        val plain = StringBuilder()

        fun flush() {
            if (plain.isNotEmpty()) out += style.copy(text = plain.toString())
            plain.clear()
        }

        var i = 0
        while (i < text.length) {
            val c = text[i]
            when {
                c == '\\' && i + 1 < text.length && text[i + 1] in ESCAPABLE -> {
                    plain.append(text[i + 1])
                    i += 2
                }
                c == '`' -> {
                    var ticks = 1
                    while (i + ticks < text.length && text[i + ticks] == '`') ticks += 1
                    val fence = "`".repeat(ticks)
                    val close = text.indexOf(fence, i + ticks)
                    if (close < 0) {
                        plain.append(fence)
                        i += ticks
                    } else {
                        flush()
                        out += style.copy(text = text.substring(i + ticks, close), code = true)
                        i = close + ticks
                    }
                }
                c == '[' -> {
                    val link = linkAt(text, i)
                    if (link == null) {
                        plain.append(c)
                        i += 1
                    } else {
                        flush()
                        parse(link.label, style.copy(link = link.url), out)
                        i = link.end
                    }
                }
                text.startsWith("**", i) || text.startsWith("__", i) || text.startsWith("~~", i) -> {
                    val marker = text.substring(i, i + 2)
                    val close = text.indexOf(marker, i + 2)
                    if (close <= i + 2 || text[i + 2].isWhitespace()) {
                        plain.append(marker)
                        i += 2
                    } else {
                        flush()
                        val inner = text.substring(i + 2, close)
                        parse(inner, if (marker == "~~") style.copy(strike = true) else style.copy(bold = true), out)
                        i = close + 2
                    }
                }
                c == '*' || c == '_' -> {
                    val close = emphasisEnd(text, i, c)
                    if (close < 0) {
                        plain.append(c)
                        i += 1
                    } else {
                        flush()
                        parse(text.substring(i + 1, close), style.copy(italic = true), out)
                        i = close + 1
                    }
                }
                else -> {
                    plain.append(c)
                    i += 1
                }
            }
        }
        flush()
    }

    private class Link(val label: String, val url: String, val end: Int)

    /** `[label](url)`：label 里允许成对的方括号；url 不含空白。 */
    private fun linkAt(text: String, start: Int): Link? {
        var depth = 0
        var close = -1
        for (j in start until text.length) {
            when (text[j]) {
                '[' -> depth += 1
                ']' -> {
                    depth -= 1
                    if (depth == 0) {
                        close = j
                        break
                    }
                }
                '\n' -> return null
            }
        }
        if (close < 0 || close + 1 >= text.length || text[close + 1] != '(') return null
        val end = text.indexOf(')', close + 2)
        if (end < 0) return null
        val url = text.substring(close + 2, end).trim()
        if (url.isEmpty() || url.any(Char::isWhitespace) || close == start + 1) return null
        return Link(text.substring(start + 1, close), url, end + 1)
    }

    /** 单个 `*` / `_` 的闭合位置；不构成斜体时返回 -1。`_` 要求在词边界（snake_case 不算）。 */
    private fun emphasisEnd(text: String, start: Int, marker: Char): Int {
        if (start + 1 >= text.length || text[start + 1].isWhitespace() || text[start + 1] == marker) return -1
        if (marker == '_' && start > 0 && text[start - 1].isLetterOrDigit()) return -1
        var j = start + 1
        while (j < text.length) {
            val c = text[j]
            if (c == '\n' && j + 1 < text.length && text[j + 1] == '\n') return -1
            if (c == marker && !text[j - 1].isWhitespace() && j > start + 1) {
                val wordBoundary = marker != '_' || j + 1 >= text.length || !text[j + 1].isLetterOrDigit()
                val single = j + 1 >= text.length || text[j + 1] != marker
                if (wordBoundary && single) return j
                if (!single) j += 1 // 跳过内嵌的 ** / __
            }
            j += 1
        }
        return -1
    }

    private fun merge(spans: List<MarkdownSpan>): List<MarkdownSpan> {
        val out = mutableListOf<MarkdownSpan>()
        for (span in spans) {
            val last = out.lastOrNull()
            if (last != null && last.copy(text = "") == span.copy(text = "")) {
                out[out.lastIndex] = last.copy(text = last.text + span.text)
            } else if (span.text.isNotEmpty()) {
                out += span
            }
        }
        return out
    }

    private const val ESCAPABLE = "\\`*_{}[]()#+-.!~>|"
}
