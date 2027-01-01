package dev.koine.android.ui.pictures

import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.network.KoineApi
import dev.koine.android.data.pictures.Pictures
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch

data class PicturesState(
    val pictures: Pictures = Pictures(),
    /** An older koined keeps none to choose. */
    val supported: Boolean = false,
    /** The agent whose picture is being chosen. */
    val choosing: String? = null,
    val saving: Boolean = false,
    val error: String? = null,
)

class PicturesController(
    private val api: KoineApi,
    private val scope: CoroutineScope,
    private val state: () -> PicturesState,
    private val describe: (ApiError) -> String,
    private val onUnauthorized: () -> Unit,
    private val update: ((PicturesState) -> PicturesState) -> Unit,
) {
    private var reading: Job? = null
    private var saving: Job? = null

    fun reset() {
        reading?.cancel()
        saving?.cancel()
        update { PicturesState() }
    }

    fun load() {
        reading?.cancel()
        reading = scope.launch {
            when (val res = api.fetchPictures()) {
                is ApiResult.Success -> update { it.copy(pictures = res.value, supported = true) }
                is ApiResult.Failure -> when (res.error) {
                    is ApiError.Unauthorized -> onUnauthorized()
                    is ApiError.NotFound -> update { it.copy(pictures = Pictures(), supported = false) }
                    // What there was still holds.
                    else -> Unit
                }
            }
        }
    }

    fun choose(agent: String) = update { it.copy(choosing = agent, error = null) }

    fun cancel() {
        if (!state().saving) update { it.copy(choosing = null, error = null) }
    }

    /** Null or blank: its own again. */
    fun save(emoji: String?) {
        val agent = state().choosing ?: return
        if (state().saving) return
        val chosen = emoji?.trim()?.ifEmpty { null }
        // An answer under way would not have it.
        reading?.cancel()
        update { it.copy(saving = true, error = null) }
        saving = scope.launch {
            when (val res = api.setPicture(agent, chosen)) {
                is ApiResult.Success -> {
                    update {
                        val now = if (chosen == null) it.pictures.chosen - agent else it.pictures.chosen + (agent to chosen)
                        it.copy(saving = false, choosing = null, pictures = it.pictures.copy(chosen = now))
                    }
                    load()
                }
                is ApiResult.Failure -> {
                    update { it.copy(saving = false, error = describe(res.error)) }
                    if (res.error is ApiError.Unauthorized) onUnauthorized()
                }
            }
        }
    }
}
