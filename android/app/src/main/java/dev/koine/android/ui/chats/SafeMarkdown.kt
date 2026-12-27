package dev.koine.android.ui.chats

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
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
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import dev.koine.android.R
import dev.koine.android.ui.theme.KoineCodeStyle
import dev.koine.android.ui.theme.KoineTheme
import dev.koine.android.ui.theme.MartianMonoFontFamily
import kotlinx.coroutines.delay

sealed interface MarkdownBlock {
    data class Paragraph(val text: String) : MarkdownBlock
    data class Heading(val level: Int, val text: String) : MarkdownBlock
    data class CodeBlock(val language: String, val code: String) : MarkdownBlock
    data class BulletItem(val text: String) : MarkdownBlock
    data class Quote(val text: String) : MarkdownBlock
}

/**
 * Parses untrusted Markdown safely:
 * - No HTML parsing or WebView
 * - No remote image loading
 * - Only http:// and https:// links are made clickable
 */
object SafeMarkdownParser {
    fun parseBlocks(markdown: String): List<MarkdownBlock> {
        val blocks = mutableListOf<MarkdownBlock>()
        val lines = markdown.replace("\r\n", "\n").split('\n')
        var i = 0
        val paragraphLines = mutableListOf<String>()

        fun flushParagraph() {
            if (paragraphLines.isNotEmpty()) {
                blocks += MarkdownBlock.Paragraph(paragraphLines.joinToString("\n"))
                paragraphLines.clear()
            }
        }

        while (i < lines.size) {
            val line = lines[i]
            val trimmed = line.trimStart()
            when {
                trimmed.startsWith("```") -> {
                    flushParagraph()
                    val lang = trimmed.removePrefix("```").trim()
                    val codeLines = mutableListOf<String>()
                    i++
                    while (i < lines.size && !lines[i].trimStart().startsWith("```")) {
                        codeLines += lines[i]
                        i++
                    }
                    blocks += MarkdownBlock.CodeBlock(lang, codeLines.joinToString("\n"))
                }
                trimmed.startsWith("### ") -> {
                    flushParagraph()
                    blocks += MarkdownBlock.Heading(3, trimmed.removePrefix("### "))
                }
                trimmed.startsWith("## ") -> {
                    flushParagraph()
                    blocks += MarkdownBlock.Heading(2, trimmed.removePrefix("## "))
                }
                trimmed.startsWith("# ") -> {
                    flushParagraph()
                    blocks += MarkdownBlock.Heading(1, trimmed.removePrefix("# "))
                }
                trimmed.startsWith("> ") -> {
                    flushParagraph()
                    blocks += MarkdownBlock.Quote(trimmed.removePrefix("> "))
                }
                trimmed.startsWith("- ") || trimmed.startsWith("* ") -> {
                    flushParagraph()
                    blocks += MarkdownBlock.BulletItem(trimmed.drop(2))
                }
                trimmed.isEmpty() -> {
                    flushParagraph()
                }
                else -> {
                    paragraphLines += line
                }
            }
            i++
        }
        flushParagraph()
        return blocks
    }

    fun isSafeHttpUrl(url: String): Boolean {
        val lower = url.trim().lowercase()
        return lower.startsWith("https://") || lower.startsWith("http://")
    }
}

@Composable
fun SafeMarkdownText(
    markdown: String,
    textColor: Color,
    isOnBrandSurface: Boolean,
    modifier: Modifier = Modifier,
) {
    val colors = KoineTheme.colors
    val blocks = remember(markdown) { SafeMarkdownParser.parseBlocks(markdown) }
    val linkColor = if (isOnBrandSurface) Color.White else colors.brandInk
    val inlineCodeBg = if (isOnBrandSurface) {
        Color.White.copy(alpha = 0.18f)
    } else {
        colors.codeBackground
    }

    Column(
        modifier = modifier,
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        for (block in blocks) {
            when (block) {
                is MarkdownBlock.Paragraph -> {
                    val annotated = remember(block.text, linkColor, inlineCodeBg) {
                        buildInlineAnnotated(block.text, linkColor, inlineCodeBg)
                    }
                    Text(
                        text = annotated,
                        style = MaterialTheme.typography.bodyMedium,
                        color = textColor,
                    )
                }
                is MarkdownBlock.Heading -> {
                    val style = when (block.level) {
                        1 -> MaterialTheme.typography.titleLarge
                        2 -> MaterialTheme.typography.titleMedium
                        else -> MaterialTheme.typography.titleSmall
                    }
                    val annotated = remember(block.text, linkColor, inlineCodeBg) {
                        buildInlineAnnotated(block.text, linkColor, inlineCodeBg)
                    }
                    Text(
                        text = annotated,
                        style = style,
                        color = textColor,
                    )
                }
                is MarkdownBlock.BulletItem -> {
                    val annotated = remember(block.text, linkColor, inlineCodeBg) {
                        buildInlineAnnotated(block.text, linkColor, inlineCodeBg)
                    }
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(
                            text = "•",
                            style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Bold),
                            color = textColor,
                        )
                        Text(
                            text = annotated,
                            style = MaterialTheme.typography.bodyMedium,
                            color = textColor,
                        )
                    }
                }
                is MarkdownBlock.Quote -> {
                    val annotated = remember(block.text, linkColor, inlineCodeBg) {
                        buildInlineAnnotated(block.text, linkColor, inlineCodeBg)
                    }
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clip(RoundedCornerShape(8.dp))
                            .background(
                                if (isOnBrandSurface) Color.White.copy(alpha = 0.12f) else colors.cardSubtle,
                            )
                            .padding(horizontal = 10.dp, vertical = 6.dp),
                    ) {
                        Text(
                            text = annotated,
                            style = MaterialTheme.typography.bodyMedium.copy(fontStyle = FontStyle.Italic),
                            color = textColor.copy(alpha = 0.9f),
                        )
                    }
                }
                is MarkdownBlock.CodeBlock -> {
                    MarkdownCodeBlock(
                        language = block.language,
                        code = block.code,
                        isOnBrandSurface = isOnBrandSurface,
                    )
                }
            }
        }
    }
}

@Composable
private fun MarkdownCodeBlock(
    language: String,
    code: String,
    isOnBrandSurface: Boolean,
) {
    val colors = KoineTheme.colors
    val context = LocalContext.current
    val haptic = LocalHapticFeedback.current
    var copied by remember { mutableStateOf(false) }

    LaunchedEffect(copied) {
        if (copied) {
            delay(1_800L)
            copied = false
        }
    }

    val bg = if (isOnBrandSurface) Color(0xFF10204A) else colors.codeBackground
    val border = if (isOnBrandSurface) Color.White.copy(alpha = 0.18f) else colors.border
    val fg = if (isOnBrandSurface) Color(0xFFF3F6FF) else colors.codeForeground
    val labelColor = if (isOnBrandSurface) Color.White.copy(alpha = 0.72f) else colors.mutedForeground

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(12.dp))
            .background(bg)
            .border(1.dp, border, RoundedCornerShape(12.dp))
            .padding(start = 10.dp, top = 4.dp, end = 4.dp, bottom = 10.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(5.dp),
            ) {
                Icon(
                    imageVector = Icons.Outlined.Terminal,
                    contentDescription = null,
                    tint = labelColor,
                    modifier = Modifier.size(14.dp),
                )
                Text(
                    text = language.ifBlank { stringResource(R.string.chats_code_label) },
                    style = MaterialTheme.typography.labelSmall,
                    color = labelColor,
                )
            }
            IconButton(
                onClick = {
                    val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                    clipboard.setPrimaryClip(ClipData.newPlainText("koine-code", code))
                    haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                    copied = true
                },
                modifier = Modifier.size(36.dp),
            ) {
                Icon(
                    imageVector = if (copied) Icons.Outlined.CheckCircle else Icons.Outlined.ContentCopy,
                    contentDescription = stringResource(R.string.approvals_copy_cd),
                    tint = if (copied) colors.online else labelColor,
                    modifier = Modifier.size(16.dp),
                )
            }
        }
        Text(
            text = code,
            style = KoineCodeStyle,
            color = fg,
            modifier = Modifier.padding(end = 6.dp),
        )
    }
}

private val INLINE_TOKEN_REGEX = Regex(
    """(`[^`\n]+`)|(\*\*[^*\n]+\*\*)|(\*[^*\n]+\*)|(\[([^\]]+)\]\(([^)]+)\))|(https?://[^\s<>()]+)""",
)

private fun buildInlineAnnotated(
    text: String,
    linkColor: Color,
    inlineCodeBg: Color,
): AnnotatedString = buildAnnotatedString {
    var cursor = 0
    for (match in INLINE_TOKEN_REGEX.findAll(text)) {
        if (match.range.first > cursor) {
            append(text.substring(cursor, match.range.first))
        }
        val full = match.value
        when {
            match.groups[1] != null -> {
                withStyle(
                    SpanStyle(
                        fontFamily = MartianMonoFontFamily,
                        background = inlineCodeBg,
                    ),
                ) {
                    append(full.removeSurrounding("`"))
                }
            }
            match.groups[2] != null -> {
                withStyle(SpanStyle(fontWeight = FontWeight.Bold)) {
                    append(full.removeSurrounding("**"))
                }
            }
            match.groups[3] != null -> {
                withStyle(SpanStyle(fontStyle = FontStyle.Italic)) {
                    append(full.removeSurrounding("*"))
                }
            }
            match.groups[4] != null -> {
                val label = match.groups[5]?.value.orEmpty()
                val url = match.groups[6]?.value.orEmpty()
                if (SafeMarkdownParser.isSafeHttpUrl(url)) {
                    pushLink(
                        LinkAnnotation.Url(
                            url = url,
                            styles = TextLinkStyles(
                                style = SpanStyle(
                                    color = linkColor,
                                    textDecoration = TextDecoration.Underline,
                                    fontWeight = FontWeight.Medium,
                                ),
                            ),
                        ),
                    )
                    append(label)
                    pop()
                } else {
                    append(label)
                }
            }
            match.groups[7] != null -> {
                val url = match.groups[7]?.value.orEmpty()
                if (SafeMarkdownParser.isSafeHttpUrl(url)) {
                    pushLink(
                        LinkAnnotation.Url(
                            url = url,
                            styles = TextLinkStyles(
                                style = SpanStyle(
                                    color = linkColor,
                                    textDecoration = TextDecoration.Underline,
                                ),
                            ),
                        ),
                    )
                    append(url)
                    pop()
                } else {
                    append(url)
                }
            }
        }
        cursor = match.range.last + 1
    }
    if (cursor < text.length) {
        append(text.substring(cursor))
    }
}
