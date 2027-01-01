package dev.koine.android.ui.chats

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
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
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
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
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import dev.koine.android.R
import dev.koine.android.ui.theme.KoineTheme
import dev.koine.android.ui.theme.MartianMonoFontFamily
import kotlinx.coroutines.delay

sealed interface MarkdownBlock {
    data class Paragraph(val text: String) : MarkdownBlock
    data class Heading(val level: Int, val text: String) : MarkdownBlock
    data class CodeBlock(val language: String, val code: String) : MarkdownBlock
    data class BulletItem(val text: String, val indent: Int = 0) : MarkdownBlock
    data class NumberedItem(val marker: String, val text: String, val indent: Int = 0) : MarkdownBlock
    data class Quote(val text: String) : MarkdownBlock
    data class Table(val headers: List<String>, val rows: List<List<String>>) : MarkdownBlock
}

/**
 * Parses untrusted Markdown safely:
 * - No HTML parsing or WebView
 * - No remote image loading
 * - Only http:// and https:// links are made clickable
 */
object SafeMarkdownParser {
    private val NUMBERED_ITEM_REGEX = Regex("""^(\d+\.)\s+(.+)$""")
    // Only the fence: text after it would otherwise be lost, not shown.
    private val CLOSING_FENCE_REGEX = Regex("""^`{3,}\s*$""")
    private val TABLE_SEP_CELL_REGEX = Regex("""^:?-{3,}:?$""")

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
            val numberedMatch = NUMBERED_ITEM_REGEX.matchEntire(trimmed)
            when {
                trimmed.startsWith("```") -> {
                    flushParagraph()
                    val lang = trimmed.removePrefix("```").trim()
                    val codeLines = mutableListOf<String>()
                    i++
                    while (i < lines.size && !CLOSING_FENCE_REGEX.matches(lines[i].trimStart())) {
                        codeLines += lines[i]
                        i++
                    }
                    blocks += MarkdownBlock.CodeBlock(lang, codeLines.joinToString("\n"))
                }
                i + 1 < lines.size && isTableHeaderAndSeparator(trimmed, lines[i + 1].trimStart()) -> {
                    flushParagraph()
                    val headers = splitTableRow(trimmed)
                    val colCount = headers.size
                    val rows = mutableListOf<List<String>>()
                    i += 2
                    while (i < lines.size && looksLikeTableRow(lines[i].trimStart())) {
                        val rawCells = splitTableRow(lines[i].trimStart())
                        val normalized = if (rawCells.size <= colCount) {
                            List(colCount) { col -> rawCells.getOrElse(col) { "" } }
                        } else {
                            rawCells.take(colCount - 1) +
                                listOf(rawCells.drop(colCount - 1).joinToString(" | "))
                        }
                        rows += normalized
                        i++
                    }
                    blocks += MarkdownBlock.Table(headers = headers, rows = rows)
                    continue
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
                    blocks += MarkdownBlock.BulletItem(trimmed.drop(2), indentOf(line))
                }
                numberedMatch != null -> {
                    flushParagraph()
                    blocks += MarkdownBlock.NumberedItem(
                        marker = numberedMatch.groupValues[1],
                        text = numberedMatch.groupValues[2],
                        indent = indentOf(line),
                    )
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

    /** Levels a list item is nested, by its leading blanks (a tab counts as four). */
    private fun indentOf(line: String): Int {
        val blanks = line.takeWhile { it == ' ' || it == '\t' }.sumOf { c -> if (c == '\t') 4L else 1L }
        return (blanks / 2).toInt().coerceAtMost(MAX_INDENT)
    }

    private const val MAX_INDENT = 4

    private fun looksLikeTableRow(trimmed: String): Boolean {
        return trimmed.contains('|') && splitTableRow(trimmed).size >= 2
    }

    private fun isTableHeaderAndSeparator(headerLine: String, separatorLine: String): Boolean {
        if (!headerLine.contains('|') || !separatorLine.contains('|')) return false
        val headers = splitTableRow(headerLine)
        val sepCells = splitTableRow(separatorLine)
        if (headers.size < 2 || headers.size != sepCells.size) return false
        return sepCells.all { TABLE_SEP_CELL_REGEX.matches(it) }
    }

    internal fun splitTableRow(trimmed: String): List<String> {
        val row = trimmed.trim().removePrefix("|")
        val cells = mutableListOf<String>()
        val current = StringBuilder()
        var backslashes = 0
        for (char in row) {
            if (char == '\\') {
                backslashes++
                continue
            }
            if (char == '|') {
                repeat(backslashes / 2) { current.append('\\') }
                if (backslashes % 2 == 0) {
                    cells += current.toString().trim()
                    current.clear()
                } else {
                    current.append('|')
                }
            } else {
                repeat(backslashes) { current.append('\\') }
                current.append(char)
            }
            backslashes = 0
        }
        repeat(backslashes) { current.append('\\') }
        if (current.isNotEmpty() || cells.isEmpty()) cells += current.toString().trim()
        return cells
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
    val blocks = remember(markdown) { SafeMarkdownParser.parseBlocks(markdown) }

    Column(
        modifier = modifier,
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        for (block in blocks) {
            MarkdownBlockView(block, textColor, isOnBrandSurface)
        }
    }
}

/**
 * One block. With [whole], nothing is left out of sight: links say where they go
 * and tables are written row by row instead of scrolling sideways.
 */
@Composable
internal fun MarkdownBlockView(
    block: MarkdownBlock,
    textColor: Color,
    isOnBrandSurface: Boolean,
    whole: Boolean = false,
) {
    val colors = KoineTheme.colors
    val linkColor = if (isOnBrandSurface) Color.White else colors.brandInk
    val inlineCodeBg = if (isOnBrandSurface) {
        Color.White.copy(alpha = 0.18f)
    } else {
        colors.codeBackground
    }

    when (block) {
        is MarkdownBlock.Paragraph -> {
            val annotated = remember(block.text, linkColor, inlineCodeBg, whole) {
                buildInlineAnnotated(block.text, linkColor, inlineCodeBg, showUrls = whole)
            }
            Text(
                text = annotated,
                style = ChatTypography.messageBody,
                color = textColor,
            )
        }
        is MarkdownBlock.Heading -> {
            val style = when (block.level) {
                1 -> ChatTypography.heading1
                2 -> ChatTypography.heading2
                else -> ChatTypography.heading3
            }
            val annotated = remember(block.text, linkColor, inlineCodeBg, whole) {
                buildInlineAnnotated(block.text, linkColor, inlineCodeBg, showUrls = whole)
            }
            Text(
                text = annotated,
                style = style,
                color = textColor,
            )
        }
        is MarkdownBlock.BulletItem -> {
            val annotated = remember(block.text, linkColor, inlineCodeBg, whole) {
                buildInlineAnnotated(block.text, linkColor, inlineCodeBg, showUrls = whole)
            }
            Row(
                modifier = Modifier.padding(start = (block.indent * 12).dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = "•",
                    style = ChatTypography.messageBody.copy(fontWeight = FontWeight.Bold),
                    color = textColor,
                )
                Text(
                    text = annotated,
                    style = ChatTypography.messageBody,
                    color = textColor,
                )
            }
        }
        is MarkdownBlock.NumberedItem -> {
            val annotated = remember(block.text, linkColor, inlineCodeBg, whole) {
                buildInlineAnnotated(block.text, linkColor, inlineCodeBg, showUrls = whole)
            }
            Row(
                modifier = Modifier.padding(start = (block.indent * 12).dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = block.marker,
                    style = ChatTypography.messageBody.copy(fontWeight = FontWeight.SemiBold),
                    color = textColor,
                )
                Text(
                    text = annotated,
                    style = ChatTypography.messageBody,
                    color = textColor,
                )
            }
        }
        is MarkdownBlock.Quote -> {
            val annotated = remember(block.text, linkColor, inlineCodeBg, whole) {
                buildInlineAnnotated(block.text, linkColor, inlineCodeBg, showUrls = whole)
            }
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(8.dp))
                    .background(
                        if (isOnBrandSurface) Color.White.copy(alpha = 0.12f) else colors.cardSubtle,
                    )
                    .padding(horizontal = 10.dp, vertical = 7.dp),
            ) {
                Text(
                    text = annotated,
                    style = ChatTypography.messageQuote,
                    color = textColor.copy(alpha = 0.92f),
                )
            }
        }
        is MarkdownBlock.Table -> if (whole) {
            WholeTable(block, textColor, linkColor, inlineCodeBg)
        } else {
            MarkdownTableBlock(
                table = block,
                textColor = textColor,
                linkColor = linkColor,
                inlineCodeBg = inlineCodeBg,
                isOnBrandSurface = isOnBrandSurface,
            )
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

/** Each row under the other, every cell after the name of its column. */
@Composable
private fun WholeTable(
    table: MarkdownBlock.Table,
    textColor: Color,
    linkColor: Color,
    inlineCodeBg: Color,
) {
    val colors = KoineTheme.colors
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .border(1.dp, colors.border, RoundedCornerShape(10.dp))
            .padding(horizontal = 12.dp, vertical = 10.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        val rows = table.rows.ifEmpty { listOf(emptyList()) }
        for (row in rows) {
            Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
                table.headers.forEachIndexed { i, header ->
                    val cell = row.getOrElse(i) { "" }
                    val line = remember(header, cell, linkColor, inlineCodeBg) {
                        buildAnnotatedString {
                            withStyle(SpanStyle(fontWeight = FontWeight.SemiBold)) {
                                append(buildInlineAnnotated(header, linkColor, inlineCodeBg, showUrls = true))
                                if (header.isNotBlank()) append(": ")
                            }
                            append(buildInlineAnnotated(cell, linkColor, inlineCodeBg, showUrls = true))
                        }
                    }
                    Text(text = line, style = ChatTypography.messageBody, color = textColor)
                }
            }
        }
    }
}

@Composable
private fun MarkdownTableBlock(
    table: MarkdownBlock.Table,
    textColor: Color,
    linkColor: Color,
    inlineCodeBg: Color,
    isOnBrandSurface: Boolean,
) {
    val colors = KoineTheme.colors
    val borderColor = if (isOnBrandSurface) Color.White.copy(alpha = 0.24f) else colors.border
    val headerBg = if (isOnBrandSurface) Color.White.copy(alpha = 0.14f) else colors.cardSubtle
    val density = LocalDensity.current
    val minColPx = with(density) { 64.dp.roundToPx() }
    val maxColPx = with(density) { 220.dp.roundToPx() }
    val strokePx = with(density) { 1.dp.toPx() }
    val colCount = table.headers.size
    val allRows = remember(table) { listOf(table.headers) + table.rows }
    val rowCount = allRows.size

    var gridColWidths by remember { mutableStateOf(IntArray(0)) }
    var gridRowHeights by remember { mutableStateOf(IntArray(0)) }

    Box(
        modifier = Modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState()),
    ) {
        Layout(
            content = {
                allRows.forEachIndexed { rowIdx, row ->
                    val cellStyle = if (rowIdx == 0) ChatTypography.tableHeader else ChatTypography.tableCell
                    for (colIdx in 0 until colCount) {
                        val cellText = row.getOrElse(colIdx) { "" }
                        val annotated = remember(cellText, linkColor, inlineCodeBg) {
                            buildInlineAnnotated(cellText, linkColor, inlineCodeBg)
                        }
                        Text(
                            text = annotated,
                            style = cellStyle,
                            color = textColor,
                            modifier = Modifier.padding(horizontal = 10.dp, vertical = 7.dp),
                        )
                    }
                }
            },
            modifier = Modifier
                .clip(RoundedCornerShape(10.dp))
                .border(1.dp, borderColor, RoundedCornerShape(10.dp))
                .drawBehind {
                    val headerH = gridRowHeights.firstOrNull()?.toFloat() ?: 0f
                    if (headerH > 0f) {
                        drawRect(
                            color = headerBg,
                            topLeft = Offset.Zero,
                            size = Size(size.width, headerH),
                        )
                    }
                    var y = 0f
                    for (r in 0 until gridRowHeights.size - 1) {
                        y += gridRowHeights[r]
                        drawLine(
                            color = borderColor,
                            start = Offset(0f, y),
                            end = Offset(size.width, y),
                            strokeWidth = strokePx,
                        )
                    }
                    var x = 0f
                    for (c in 0 until gridColWidths.size - 1) {
                        x += gridColWidths[c]
                        drawLine(
                            color = borderColor,
                            start = Offset(x, 0f),
                            end = Offset(x, size.height),
                            strokeWidth = strokePx,
                        )
                    }
                },
        ) { measurables, _ ->
            val cellConstraints = Constraints(minWidth = 0, maxWidth = maxColPx)
            val placeables = measurables.map { it.measure(cellConstraints) }
            val colWidths = IntArray(colCount) { minColPx }
            val rowHeights = IntArray(rowCount)

            for (r in 0 until rowCount) {
                for (c in 0 until colCount) {
                    val p = placeables[r * colCount + c]
                    if (p.width > colWidths[c]) colWidths[c] = p.width
                    if (p.height > rowHeights[r]) rowHeights[r] = p.height
                }
            }

            gridColWidths = colWidths
            gridRowHeights = rowHeights

            val totalWidth = colWidths.sum()
            val totalHeight = rowHeights.sum()

            layout(totalWidth, totalHeight) {
                var yPos = 0
                for (r in 0 until rowCount) {
                    var xPos = 0
                    for (c in 0 until colCount) {
                        placeables[r * colCount + c].placeRelative(xPos, yPos)
                        xPos += colWidths[c]
                    }
                    yPos += rowHeights[r]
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
                    style = ChatTypography.threadBadge,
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
            style = ChatTypography.codeBlock,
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
    showUrls: Boolean = false,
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
                        fontSize = ChatTypography.inlineCodeSize,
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
                if (showUrls && url != label) append(" ($url)")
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
