package com.ccpanes.chat.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ccpanes.chat.MarkdownBlock
import com.ccpanes.chat.MarkdownInline
import com.ccpanes.chat.MarkdownParser
import com.ccpanes.chat.MarkdownSpan
import kotlinx.coroutines.delay

/**
 * Markdown 渲染（[MarkdownParser] 分块 + [MarkdownInline] 行内样式），版式对齐桌面 `.agent-chat-prose`：
 * 正文 15sp / 行高 1.8（窄 14sp）、标题 600 字重按 1.45 / 1.25 / 1.08em、列表符号用 secondary、
 * 引用左 2dp 竖线、行内代码 message-bg 底、代码块描边 + 圆角 12 + 13sp。流式输出直接传不断增长的全文即可。
 *
 * @param fontSize 正文字号（sp）；默认取 [LocalChatMetrics]。
 * @param selectable 是否可长按选择文字。
 */
@Composable
fun MarkdownView(
    text: String,
    modifier: Modifier = Modifier,
    fontSize: Float = LocalChatMetrics.current.proseSize,
    selectable: Boolean = true,
) {
    val blocks = remember(text) { MarkdownParser.parse(text) }
    val body: @Composable () -> Unit = {
        Column(modifier) {
            blocks.forEachIndexed { index, block ->
                val top = if (index == 0) 0f else MarkdownMetrics.gap(block, blocks[index - 1], fontSize)
                Box(Modifier.padding(top = top.dp)) { MarkdownBlockView(block, fontSize) }
            }
        }
    }
    if (selectable) SelectionContainer(content = body) else body()
}

internal object MarkdownMetrics {
    /** 块间距：段落 1em、标题上 1.4em、相邻列表项 .3em、代码块 1em。 */
    fun gap(block: MarkdownBlock, previous: MarkdownBlock, size: Float): Float = when {
        previous is MarkdownBlock.Bullet && block is MarkdownBlock.Bullet -> size * 0.3f
        block is MarkdownBlock.Heading -> size * 1.3f
        previous is MarkdownBlock.Heading -> size * 0.6f
        else -> size * 0.9f
    }
}

@Composable
private fun MarkdownBlockView(block: MarkdownBlock, size: Float) {
    val colors = CT.colors
    val prose = TextStyle(fontSize = size.sp, lineHeight = (size * 1.7f).sp, color = colors.textPrimary)
    when (block) {
        is MarkdownBlock.Heading -> {
            val scale = when {
                block.level <= 1 -> 1.45f
                block.level == 2 -> 1.25f
                block.level <= 4 -> 1.08f
                else -> 1f
            }
            Text(
                markdownInline(block.text, size, colors),
                style = prose.copy(fontSize = (size * scale).sp, lineHeight = (size * scale * 1.35f).sp, fontWeight = FontWeight.SemiBold),
            )
        }
        is MarkdownBlock.Paragraph -> Text(markdownInline(block.text, size, colors), style = prose)
        is MarkdownBlock.Bullet -> Row(
            Modifier.padding(start = (size * 0.4f).dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                block.ordered?.let { "$it." } ?: "•",
                style = prose.copy(color = colors.textSecondary, fontFeatureSettings = "tnum"),
            )
            Text(markdownInline(block.text, size, colors), style = prose, modifier = Modifier.weight(1f))
        }
        is MarkdownBlock.Quote -> Row(Modifier.height(IntrinsicSize.Min)) {
            Box(Modifier.width(2.dp).fillMaxHeight().background(colors.border))
            Text(
                markdownInline(block.text, size, colors),
                style = prose.copy(color = colors.textSecondary),
                modifier = Modifier.padding(start = (size - 2).dp),
            )
        }
        is MarkdownBlock.Code -> CodeBlockView(language = block.language, text = block.text)
        MarkdownBlock.Rule -> Box(
            Modifier.padding(vertical = (size * 0.5f).dp).fillMaxWidth().height(1.dp).background(colors.border),
        )
    }
}

/** 行内 Markdown → 带样式文字：行内代码等宽 .88em + message-bg 底，链接下划线可点。 */
fun markdownInline(text: String, size: Float, colors: ChatColors): AnnotatedString =
    markdownAnnotated(MarkdownInline.parse(text), size, colors)

internal fun markdownAnnotated(spans: List<MarkdownSpan>, size: Float, colors: ChatColors): AnnotatedString =
    buildAnnotatedString {
        for (span in spans) {
            val style = SpanStyle(
                fontWeight = if (span.bold) FontWeight.SemiBold else null,
                fontStyle = if (span.italic) FontStyle.Italic else null,
                textDecoration = if (span.strike) TextDecoration.LineThrough else null,
                fontFamily = if (span.code) FontFamily.Monospace else null,
                fontSize = if (span.code) (size * 0.88f).sp else androidx.compose.ui.unit.TextUnit.Unspecified,
                background = if (span.code) colors.messageBg else Color.Unspecified,
            )
            val link = span.link
            if (link != null) {
                val linkStyle = TextLinkStyles(SpanStyle(color = colors.accent, textDecoration = TextDecoration.Underline))
                withLink(LinkAnnotation.Url(link, linkStyle)) { withStyle(style) { append(span.text) } }
            } else {
                withStyle(style) { append(span.text) }
            }
        }
    }

/** 代码块（桌面 prose pre）：描边 + 圆角 12 + message-bg 底、13sp 等宽、横向滚动；右上角复制。 */
@Composable
fun CodeBlockView(language: String?, text: String, modifier: Modifier = Modifier) {
    val colors = CT.colors
    val shape = RoundedCornerShape(12.dp)
    Box(modifier.fillMaxWidth().clip(shape).background(colors.messageBg).border(1.dp, colors.border, shape)) {
        Text(
            text,
            style = CT.mono(13.sp).copy(lineHeight = 19.5.sp, color = colors.textPrimary),
            softWrap = false,
            modifier = Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 18.dp, vertical = 16.dp),
        )
        CopyButton(
            text = text,
            label = language?.let { "复制 $it 代码" } ?: "复制代码",
            iconSize = 13,
            boxSize = 28,
            modifier = Modifier.align(Alignment.TopEnd).padding(4.dp),
        )
    }
}

/** 复制按钮：点后短暂变成对勾。 */
@Composable
internal fun CopyButton(text: String, label: String, iconSize: Int, boxSize: Int, modifier: Modifier = Modifier) {
    val context = LocalContext.current
    var copied by remember { mutableStateOf(false) }
    LaunchedEffect(copied) {
        if (copied) {
            delay(1200)
            copied = false
        }
    }
    Box(
        modifier
            .size(boxSize.dp)
            .clip(RoundedCornerShape(6.dp))
            .clickable(role = Role.Button, onClickLabel = label) {
                copyToClipboard(context, text)
                copied = true
            },
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            if (copied) Icons.Filled.Check else Icons.Filled.ContentCopy,
            contentDescription = if (copied) "已复制" else label,
            tint = CT.textTertiary,
            modifier = Modifier.size(iconSize.dp),
        )
    }
}
