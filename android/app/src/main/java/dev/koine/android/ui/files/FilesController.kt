package dev.koine.android.ui.files

import android.content.Context
import dev.koine.android.R
import dev.koine.android.data.files.BusFile
import dev.koine.android.data.files.FilesLogic
import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.model.MessageAttachment
import dev.koine.android.data.network.KoineApi
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancelChildren
import kotlinx.coroutines.launch

data class FilesState(
    val open: Boolean = false,
    val loading: Boolean = false,
    val files: List<BusFile>? = null,
    val agent: String? = null,
    /** An older koined has no such list. */
    val unsupported: Boolean = false,
    val error: String? = null,
    /** Those about to be deleted, asked first: there is no way back. */
    val asking: List<BusFile> = emptyList(),
    val deleting: Boolean = false,
)

/** Every file the bus keeps, to delete them before they expire. */
class FilesController(
    private val context: Context,
    private val api: KoineApi,
    scope: CoroutineScope,
    private val state: () -> FilesState,
    private val describe: (ApiError) -> String,
    private val onUnauthorized: () -> Unit,
    /** The messages on screen no longer offer them. */
    private val onDeleted: (keys: Set<String>) -> Unit,
    private val say: (String) -> Unit,
    private val update: ((FilesState) -> FilesState) -> Unit,
) {
    private val jobs = SupervisorJob(scope.coroutineContext[Job])
    private val scope = CoroutineScope(scope.coroutineContext + jobs)
    private var reading: Job? = null

    fun reset() {
        jobs.cancelChildren()
        update { FilesState() }
    }

    /** A deletion already sent goes on, and says how it ended. */
    fun close() {
        reading?.cancel()
        update { FilesState(deleting = it.deleting) }
    }

    fun open() {
        update { FilesState(open = true, deleting = it.deleting) }
        load()
    }

    fun load() {
        reading?.cancel()
        reading = scope.launch { fetch() }
    }

    fun show(agent: String?) = update { it.copy(agent = agent) }

    fun ask(files: List<BusFile>) {
        if (files.isNotEmpty() && !state().deleting) update { it.copy(asking = files) }
    }

    /** From a message: the bus says first whether they are the work of a task. */
    fun askFor(attachments: List<MessageAttachment>) {
        if (state().deleting) return
        reading?.cancel()
        reading = scope.launch {
            when (val res = api.fetchBusFiles()) {
                is ApiResult.Success -> ask(FilesLogic.toDelete(attachments, res.value.files))
                is ApiResult.Failure -> when (res.error) {
                    is ApiError.Unauthorized -> onUnauthorized()
                    is ApiError.NotFound -> say(context.getString(R.string.files_unsupported))
                    else -> say(describe(res.error))
                }
            }
        }
    }

    fun cancel() = update { it.copy(asking = emptyList()) }

    fun delete() {
        val files = state().asking
        if (files.isEmpty() || state().deleting) return
        update { it.copy(asking = emptyList(), deleting = true) }
        scope.launch {
            val gone = mutableSetOf<String>()
            var error: ApiError? = null
            for (keys in files.map { it.key }.chunked(FilesLogic.KEYS_AT_ONCE)) {
                when (val res = api.deleteBusFiles(keys)) {
                    is ApiResult.Success -> gone += keys - res.value.failed.toSet()
                    is ApiResult.Failure -> error = res.error
                }
                if (error != null) break
            }
            update { s -> s.copy(deleting = false, files = s.files?.filterNot { it.key in gone }) }
            onDeleted(gone)
            val left = files.size - gone.size
            when {
                error is ApiError.Unauthorized -> return@launch onUnauthorized()
                left == 0 -> say(context.resources.getQuantityString(R.plurals.files_deleted, gone.size, gone.size))
                else -> say(
                    context.resources.getQuantityString(R.plurals.files_not_deleted, left, left) +
                        error?.let { " " + describe(it) }.orEmpty(),
                )
            }
            if (state().open) load()
        }
    }

    private suspend fun fetch() {
        update { it.copy(loading = true) }
        when (val res = api.fetchBusFiles()) {
            is ApiResult.Success -> update { it.copy(loading = false, files = res.value.files, error = null, unsupported = false) }
            is ApiResult.Failure -> when (res.error) {
                is ApiError.Unauthorized -> onUnauthorized()
                is ApiError.NotFound -> update { it.copy(loading = false, files = null, unsupported = true) }
                else -> update { it.copy(loading = false, error = describe(res.error)) }
            }
        }
    }
}
