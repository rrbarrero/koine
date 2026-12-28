package dev.koine.android.ui.speech

import dev.koine.android.data.model.ChatMessage
import java.util.Locale

internal data class ReadingStart(val id: Int, val message: ChatMessage?) {
    fun owns(current: ChatMessage?) = message === current
}

internal data class LocalVoice(
    val name: String,
    val locale: Locale,
    val network: Boolean,
    val missing: Boolean,
    val quality: Int = 0,
)

internal fun Locale.languageKey(): String =
    runCatching { isO3Language }.getOrDefault(language)

internal fun selectVoice(
    voices: List<LocalVoice>,
    language: Locale,
    fallback: Locale,
    defaultName: String? = null,
): LocalVoice? {
    val requested = language.languageKey()
    val available = voices.filterNot { it.network || it.missing }
    return available.minWithOrNull(
        compareByDescending<LocalVoice> { it.locale.languageKey() == requested }
            .thenByDescending { it.name == defaultName && it.locale.languageKey() == requested }
            .thenByDescending { it.locale.languageKey() == fallback.languageKey() }
            .thenByDescending { fallback.country.isNotEmpty() && it.locale.country == fallback.country }
            .thenByDescending { it.quality }
            .thenBy { it.name },
    )
}

internal interface SpeechEngine {
    fun enqueue(phrase: Phrase, id: String)
    fun stop()
}

/** Each replacement or interruption invalidates callbacks from the old queue. */
internal class Playback(private val engine: SpeechEngine, private val finished: () -> Unit) {
    private var generation = 0L
    private var index = 0
    private var phrases = emptyList<Phrase>()
    private var paused = false

    fun start(text: List<Phrase>, initiallyPaused: Boolean = false) {
        stop()
        phrases = text
        index = 0
        paused = initiallyPaused
        if (phrases.isEmpty()) finished() else if (!paused) enqueue()
    }

    private fun enqueue() {
        for (i in index until phrases.size) engine.enqueue(phrases[i], "$generation:$i")
    }

    fun isCurrent(id: String) = !paused && index < phrases.size && id == "$generation:$index"

    fun complete(id: String) {
        if (!isCurrent(id)) return
        index++
        if (index == phrases.size) finished()
    }

    fun pause() {
        if (paused || index >= phrases.size) return
        paused = true
        generation++
        engine.stop()
    }

    fun resume() {
        if (!paused) return
        paused = false
        enqueue()
    }

    fun stop() {
        generation++
        paused = false
        phrases = emptyList()
        engine.stop()
    }
}
