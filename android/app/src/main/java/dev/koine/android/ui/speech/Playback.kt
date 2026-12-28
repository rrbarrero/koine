package dev.koine.android.ui.speech

import java.util.Locale

internal data class LocalVoice(
    val name: String,
    val locale: Locale,
    val network: Boolean,
    val missing: Boolean,
)

internal fun selectVoice(voices: List<LocalVoice>, language: Locale, fallback: Locale): LocalVoice? {
    val available = voices.filterNot { it.network || it.missing }
    return available.firstOrNull { it.locale == language }
        ?: available.firstOrNull { it.locale.language == language.language }
        ?: available.firstOrNull { it.locale.language == fallback.language }
        ?: available.firstOrNull()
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
