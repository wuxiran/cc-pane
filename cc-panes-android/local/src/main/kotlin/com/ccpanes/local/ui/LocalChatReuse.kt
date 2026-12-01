package com.ccpanes.local.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ChevronRight
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.Psychology
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ccpanes.chat.MarkdownBlock
import com.ccpanes.chat.MarkdownInline
import com.ccpanes.chat.MarkdownParser
import com.ccpanes.core.design.DK

// iOS 的本机对话页直接复用远程对话（Chat/UI）的 UserBubble / ThoughtRow / MarkdownView / NoticeRow。
// 这里集中放本页用到的这四个入口，方便与 `:chat` 的同名组件对齐。

/** 用户消息：右对齐圆角气泡。 */
@Composable
internal fun LocalUserBubble(text: String, modifier: Modifier = Modifier) {
    Box(modifier.fillMaxWidth().padding(start = 56.dp), contentAlignment = Alignment.CenterEnd) {
        SelectionContainer {
            Text(
                text,
                style = LT.subheadline.copy(lineHeight = 22.sp),
                color = MaterialTheme.colorScheme.onSurface,
                modifier = Modifier
                    .background(DK.inset, RoundedCornerShape(24.dp))
                    .padding(horizontal = 14.dp, vertical = 10.dp),
            )
        }
    }
}

/** 思考块：折叠成一行状态，流式中自动展开、收口后自动折叠；用户手动切换过就尊重用户。 */
@Composable
internal fun LocalThoughtRow(text: String, done: Boolean, modifier: Modifier = Modifier) {
    var userChoice by remember { mutableStateOf<Boolean?>(null) }
    val expanded = userChoice ?: !done
    val tint = DK.colors.secondary
    Column(modifier.fillMaxWidth()) {
        Row(
            Modifier.fillMaxWidth().heightIn(min = 32.dp).clickable { userChoice = !expanded },
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(
                if (expanded) Icons.Filled.ExpandMore else Icons.Filled.ChevronRight,
                contentDescription = if (expanded) "已展开" else "已折叠", tint = tint, modifier = Modifier.size(14.dp),
            )
            if (done) {
                Icon(Icons.Filled.Psychology, contentDescription = null, tint = tint, modifier = Modifier.size(14.dp))
            } else {
                CircularProgressIndicator(Modifier.size(12.dp), color = tint, strokeWidth = 1.5.dp)
            }
            Text(if (done) "思考过程" else "正在思考…", style = LT.footnote, color = tint, maxLines = 1)
        }
        if (expanded) {
            Row(Modifier.padding(start = 7.dp).heightIn(max = 288.dp)) {
                Box(Modifier.width(1.dp).fillMaxHeight().background(DK.colors.gray.copy(alpha = 0.4f)))
                SelectionContainer(Modifier.verticalScroll(rememberScrollState())) {
                    Text(
                        text,
                        style = LT.footnote.copy(fontStyle = FontStyle.Italic, lineHeight = 20.sp),
                        color = tint,
                        modifier = Modifier.fillMaxWidth().padding(start = 12.dp, top = 8.dp, bottom = 8.dp),
                    )
                }
            }
        }
    }
}

/** 助手正文（Markdown）：分块与行内解析用 `:chat` 的 [MarkdownParser] / [MarkdownInline]，这里只负责排版。 */
@Composable
internal fun LocalMarkdown(text: String, modifier: Modifier = Modifier) {
    val blocks = remember(text) { MarkdownParser.parse(text) }
    val onSurface = MaterialTheme.colorScheme.onSurface
    val linkColor = MaterialTheme.colorScheme.primary
    val codeBackground = DK.inset
    val prose = LT.subheadline.copy(lineHeight = 22.sp, color = onSurface)

    fun inline(source: String): AnnotatedString = buildAnnotatedString {
        for (span in MarkdownInline.parse(source)) {
            val style = SpanStyle(
                fontWeight = if (span.bold) FontWeight.SemiBold else null,
                fontStyle = if (span.italic) FontStyle.Italic else null,
                fontFamily = if (span.code) FontFamily.Monospace else null,
                background = if (span.code) codeBackground else Color.Unspecified,
                textDecoration = when {
                    span.strike -> TextDecoration.LineThrough
                    span.link != null -> TextDecoration.Underline
                    else -> null
                },
                color = if (span.link != null) linkColor else Color.Unspecified,
            )
            withStyle(style) { append(span.text) }
        }
    }

    SelectionContainer(modifier) {
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            for (block in blocks) {
                when (block) {
                    is MarkdownBlock.Heading -> Text(
                        inline(block.text),
                        style = prose.copy(fontSize = if (block.level <= 1) 20.sp else if (block.level == 2) 18.sp else 16.sp, lineHeight = 26.sp, fontWeight = FontWeight.SemiBold),
                    )
                    is MarkdownBlock.Paragraph -> Text(inline(block.text), style = prose)
                    is MarkdownBlock.Bullet -> Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text(block.ordered ?: "•", style = prose, color = DK.colors.secondary)
                        Text(inline(block.text), style = prose)
                    }
                    is MarkdownBlock.Quote -> Row(Modifier.height(IntrinsicSize.Min)) {
                        Box(Modifier.width(2.dp).fillMaxHeight().background(DK.colors.gray.copy(alpha = 0.5f)))
                        Text(inline(block.text), style = prose, color = DK.colors.secondary, modifier = Modifier.padding(start = 10.dp))
                    }
                    is MarkdownBlock.Code -> Text(
                        block.text,
                        style = LT.footnote.copy(fontFamily = FontFamily.Monospace, lineHeight = 19.sp, color = onSurface),
                        modifier = Modifier
                            .fillMaxWidth()
                            .background(codeBackground, RoundedCornerShape(10.dp))
                            .horizontalScroll(rememberScrollState())
                            .padding(12.dp),
                    )
                    MarkdownBlock.Rule -> HorizontalDivider(color = DK.colors.gray.copy(alpha = 0.3f))
                }
            }
        }
    }
}

/** 系统提示：居中小字，不抢正文视线。 */
@Composable
internal fun LocalNoticeRow(text: String, icon: ImageVector = Icons.Filled.Info, modifier: Modifier = Modifier) {
    Row(
        modifier.widthIn(min = 0.dp),
        horizontalArrangement = Arrangement.spacedBy(4.dp, Alignment.CenterHorizontally),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(icon, contentDescription = null, tint = DK.colors.gray, modifier = Modifier.size(12.dp))
        Text(text, style = LT.caption, color = DK.colors.gray)
    }
}
