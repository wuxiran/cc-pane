package com.ccpanes.chat

import org.junit.Test
import kotlin.test.assertEquals

class MarkdownParserTests {
    @Test
    fun blocks() {
        val blocks = MarkdownParser.parse(
            listOf("## 标题", "第一段", "续行", "", "- 项一", "2. 项二", "> 引用", "```swift", "let a = 1", "```").joinToString("\n"),
        )
        assertEquals(
            listOf(
                MarkdownBlock.Heading(level = 2, text = "标题"),
                MarkdownBlock.Paragraph("第一段\n续行"),
                MarkdownBlock.Bullet("项一", ordered = null),
                MarkdownBlock.Bullet("项二", ordered = "2"),
                MarkdownBlock.Quote("引用"),
                MarkdownBlock.Code(language = "swift", text = "let a = 1"),
            ),
            blocks,
        )
    }

    @Test
    fun unclosedFenceWhileStreamingIsCode() {
        assertEquals(
            listOf(MarkdownBlock.Paragraph("看："), MarkdownBlock.Code(language = null, text = "foo")),
            MarkdownParser.parse("看：\n```\nfoo"),
        )
    }

    @Test
    fun hashWithoutSpaceIsParagraph() {
        assertEquals(listOf<MarkdownBlock>(MarkdownBlock.Paragraph("#tag")), MarkdownParser.parse("#tag"))
    }

    @Test
    fun ruleAndIndentedCodeKeepWhitespace() {
        assertEquals(
            listOf(MarkdownBlock.Rule, MarkdownBlock.Code("kt", "  indented\n\nnext")),
            MarkdownParser.parse("---\n```kt\n  indented\n\nnext\n```"),
        )
    }

    // 行内样式：iOS 交给 AttributedString(markdown:)，Android 自己切，这里把口径钉住。

    @Test
    fun inlineStyles() {
        assertEquals(
            listOf(
                MarkdownSpan("先看 "), MarkdownSpan("reset()", code = true), MarkdownSpan(" 的 "),
                MarkdownSpan("逐帧", bold = true), MarkdownSpan(" 比对，"), MarkdownSpan("注意", italic = true),
                MarkdownSpan(" "), MarkdownSpan("旧的", strike = true),
            ),
            MarkdownInline.parse("先看 `reset()` 的 **逐帧** 比对，*注意* ~~旧的~~"),
        )
    }

    @Test
    fun inlineLinkAndNesting() {
        assertEquals(
            listOf(MarkdownSpan("见 "), MarkdownSpan("文档", link = "https://example.com/a_b"), MarkdownSpan("。")),
            MarkdownInline.parse("见 [文档](https://example.com/a_b)。"),
        )
        assertEquals(
            listOf(MarkdownSpan("粗", bold = true), MarkdownSpan("code", bold = true, code = true)),
            MarkdownInline.parse("**粗`code`**"),
        )
        assertEquals("粗code", MarkdownInline.plainText("**粗`code`**"))
    }

    @Test
    fun inlineHalfWrittenSyntaxStaysLiteral() {
        assertEquals(listOf(MarkdownSpan("流式 **半截")), MarkdownInline.parse("流式 **半截"))
        assertEquals(listOf(MarkdownSpan("`没闭合")), MarkdownInline.parse("`没闭合"))
        assertEquals(listOf(MarkdownSpan("snake_case_name 与 2 * 3 * 4")), MarkdownInline.parse("snake_case_name 与 2 * 3 * 4"))
        assertEquals(listOf(MarkdownSpan("[不是链接] (x)")), MarkdownInline.parse("[不是链接] (x)"))
        assertEquals(listOf(MarkdownSpan("*字面*")), MarkdownInline.parse("\\*字面\\*"))
    }
}
