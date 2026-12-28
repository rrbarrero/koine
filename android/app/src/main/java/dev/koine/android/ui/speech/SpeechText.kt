package dev.koine.android.ui.speech

import dev.koine.android.ui.chats.MarkdownBlock
import java.text.BreakIterator
import java.util.Locale

internal data class SpeechLabels(
    val code: String,
    val link: String,
    val identifier: String,
    val attachments: String,
)

internal data class Phrase(val text: String, val pauseAfter: Boolean = false)

private val tokens = Regex(
    """\[([^\]]*)\]\([^)]+\)|https?://[^\s<>()]+|(?i:\b(?:[a-f0-9]{16,}|[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12})\b)|(?:[A-Za-z]:)?(?:[~/\\]|[.\w-]+[/\\])(?:[^\s/\\]+[/\\])+[^\s/\\]+""",
)
private val formatting = Regex(
    """(?<![\p{L}\p{N}_])(\*\*|__|\*|_)(?=\S)([^\n]+?)(?<!\s)\1(?![\p{L}\p{N}_])|(\x60|~~)([^\n]+?)\3""",
)

private fun plainText(text: String, labels: SpeechLabels): String {
    var unformatted = text
    while (true) {
        val stripped = formatting.replace(unformatted) { it.groupValues[2].ifEmpty { it.groupValues[4] } }
        if (stripped == unformatted) break
        unformatted = stripped
    }
    return tokens.replace(unformatted) { match ->
        val value = match.value
        when {
            value.startsWith("[") -> match.groupValues[1].ifBlank { labels.link }
            value.startsWith("http", ignoreCase = true) -> labels.link
            '/' in value || '\\' in value -> {
                if (value.all { it.isDigit() || it == '/' || it == '\\' }) value
                else value.substringAfterLast('/').substringAfterLast('\\')
            }
            else -> labels.identifier
        }
    }.trim()
}

internal fun speechBlocks(
    blocks: List<MarkdownBlock>,
    labels: SpeechLabels,
): List<String> = buildList {
    for (block in blocks) {
        val text = when (block) {
            is MarkdownBlock.CodeBlock -> labels.code
            is MarkdownBlock.Paragraph -> plainText(block.text, labels)
            is MarkdownBlock.Heading -> plainText(block.text, labels)
            is MarkdownBlock.Quote -> plainText(block.text, labels)
            is MarkdownBlock.BulletItem -> plainText(block.text, labels)
            is MarkdownBlock.NumberedItem -> plainText(block.text, labels)
            is MarkdownBlock.Table -> block.rows.joinToString(". ") { row ->
                row.mapIndexed { index, cell ->
                    val header = plainText(block.headers[index], labels)
                    "$header: ${plainText(cell, labels)}"
                }.joinToString(", ")
            }
        }
        if (text.isNotBlank()) add(text)
    }
    if (labels.attachments.isNotBlank()) add(labels.attachments)
}

internal fun splitSpeech(blocks: List<String>, locale: Locale, limit: Int): List<Phrase> = buildList {
    require(limit >= 2)
    val sentences = BreakIterator.getSentenceInstance(locale)
    for (block in blocks) {
        val first = size
        sentences.setText(block)
        var start = sentences.first()
        var end = sentences.next()
        while (end != BreakIterator.DONE) {
            while (start < end) {
                var cut = minOf(start + limit, end)
                if (cut < end) {
                    val space = block.lastIndexOf(' ', cut)
                    if (space > start) cut = space
                    if (block[cut - 1].isHighSurrogate()) cut--
                }
                val text = block.substring(start, cut).trim()
                if (text.isNotEmpty()) add(Phrase(text))
                start = cut
            }
            end = sentences.next()
        }
        if (size > first) this[lastIndex] = last().copy(pauseAfter = true)
    }
}
