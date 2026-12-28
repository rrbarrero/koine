package dev.koine.android.ui.speech

import dev.koine.android.data.model.ChatMessage
import dev.koine.android.ui.chats.SafeMarkdownParser
import java.util.Locale
import org.junit.Assert.*
import org.junit.Test

class ReadAloudTest {
    private val labels = SpeechLabels("code", "link", "identifier", "")
    private fun read(text: String) = speechBlocks(SafeMarkdownParser.parseBlocks(text), labels)

    @Test
    fun stripsFormattingAndShortensReferences() {
        val text = """
            # **Release**
            [Details](https://example.com) https://example.com
            > 12ab34cd56ef78ab 12345678-1234-1234-1234-123456789abc
            1. /tmp/src/file.kt and *hello* 👋
        """.trimIndent()
        assertEquals(
            listOf("Release", "Details link", "identifier identifier", "file.kt and hello 👋"),
            read(text),
        )
        assertEquals(listOf("code"), read("```kotlin\nprintln(42)\n```"))
    }

    @Test
    fun tablesRepeatHeadersAndAttachmentsFollowTheText() {
        val blocks = SafeMarkdownParser.parseBlocks("A | B\n--- | ---\n1 | 2\n3 | 4")
        assertEquals(
            listOf("A: 1, B: 2. A: 3, B: 4", "2 files"),
            speechBlocks(blocks, labels.copy(attachments = "2 files")),
        )
        assertTrue(read("  \n").isEmpty())
    }

    @Test
    fun sentencesAndLongWordsRespectLimitAndSurrogatePairs() {
        val parts = splitSpeech(listOf("Hello. World!", "😀😀😀😀"), Locale.ENGLISH, 7)
        assertEquals(listOf("Hello.", "World!", "😀😀😀", "😀"), parts.map { it.text })
        assertEquals(listOf(false, true, false, true), parts.map { it.pauseAfter })
        assertTrue(parts.all { it.text.length <= 7 })
    }

    @Test
    fun picksOnlyInstalledOfflineVoices() {
        val spanish = LocalVoice("es", Locale.forLanguageTag("es"), false, false)
        val english = LocalVoice("en", Locale.ENGLISH, false, false)
        val unavailable = listOf(spanish.copy(network = true), spanish.copy(missing = true))
        assertNull(selectVoice(unavailable, spanish.locale, Locale.ENGLISH))
        assertEquals(english, selectVoice(unavailable + english, spanish.locale, Locale.ENGLISH))
        assertEquals(spanish, selectVoice(unavailable + english + spanish, spanish.locale, Locale.ENGLISH))
    }

    @Test
    fun interruptedQueueResumesCurrentPhraseAndIgnoresOldCallbacks() {
        val queue = mutableListOf<Pair<String, String>>()
        var completed = 0
        val engine = object : SpeechEngine {
            override fun enqueue(phrase: Phrase, id: String) { queue += phrase.text to id }
            override fun stop() { queue.clear() }
        }
        val playback = Playback(engine) { completed++ }
        playback.start(listOf(Phrase("first"), Phrase("second")))
        playback.complete(queue.first().second)
        val old = queue.last().second
        playback.pause()
        assertTrue(queue.isEmpty())
        playback.resume()
        assertEquals("second", queue.single().first)
        playback.complete(old)
        assertEquals(0, completed)
        val interrupted = queue.single().second
        playback.start(listOf(Phrase("replacement")))
        playback.complete(interrupted)
        assertEquals(0, completed)
        playback.complete(queue.single().second)
        assertEquals(1, completed)
        playback.start(listOf(Phrase("stop")))
        val stopped = queue.single().second
        playback.stop()
        playback.complete(stopped)
        assertEquals(1, completed)
        assertTrue(queue.isEmpty())
    }

    @Test
    fun keepsDatesAndIdentifiersAndUnwrapsNestedFormatting() {
        assertEquals(listOf("24/12/2026 y 1/2/3"), read("24/12/2026 y 1/2/3"))
        assertEquals(listOf("mark_read y last_at, a*b*c"), read("mark_read y last_at, a*b*c"))
        assertEquals(listOf("mark_read y last_at"), read("**`mark_read`** y _`last_at`_"))
        assertEquals(listOf("código y texto"), read("**`código`** y *texto*"))
        assertEquals(listOf("log.txt"), read("/var/2026/12/log.txt"))
    }

    @Test
    fun prefersDefaultThenRegionQualityAndNameRegardlessOfEngineOrder() {
        val spanish = Locale.forLanguageTag("es-ES")
        val chosen = LocalVoice("chosen", Locale.forLanguageTag("spa-MX"), false, false, 100)
        val regional = LocalVoice("regional", spanish, false, false, 200)
        val higher = regional.copy(name = "higher", quality = 300)
        val alphabetic = higher.copy(name = "alpha")
        val foreign = LocalVoice("foreign", Locale.ENGLISH, false, false, 500)
        val voices = listOf(chosen, regional, higher, alphabetic, foreign)
        for (order in listOf(voices, voices.reversed())) {
            assertEquals(chosen, selectVoice(order, spanish, spanish, "chosen"))
            assertEquals(alphabetic, selectVoice(order, spanish, spanish, "foreign"))
            assertEquals(regional, selectVoice(listOf(chosen.copy(quality = 500), regional), spanish, spanish))
            assertEquals(higher, selectVoice(listOf(regional, higher), spanish, spanish))
            assertEquals(alphabetic, selectVoice(order.map { it.copy(network = it == chosen) }, spanish, spanish, "chosen"))
        }
        assertEquals(spanish.languageKey(), chosen.locale.languageKey())
    }

    @Test
    fun finishingAnOldStartCannotClearTheNextRequest() {
        val first = ChatMessage("first")
        val second = ChatMessage("second")
        val start = ReadingStart(4, first)
        assertTrue(start.owns(first))
        assertFalse(start.owns(second))
        assertFalse(start.owns(first.copy()))
        assertFalse(start.owns(null))
        val cancelled = ReadingStart(5, null)
        assertFalse(cancelled.owns(second))
        assertTrue(cancelled.owns(null))
    }
}
