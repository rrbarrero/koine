package dev.koine.android.ui.record

import android.content.Context
import dev.koine.android.R
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.network.KoineApi
import dev.koine.android.data.record.ClearRequest
import dev.koine.android.data.record.FixRequest
import dev.koine.android.data.record.LogFile
import dev.koine.android.data.record.RecordFilter
import dev.koine.android.data.record.RecordLogic
import dev.koine.android.data.record.RecordReader
import dev.koine.android.data.record.RecordRow
import dev.koine.android.data.record.RequestRecord
import java.time.LocalDate
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancelChildren
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** [undo]: the clear it can take back. */
data class RecordNotice(val text: String, val isError: Boolean = false, val undo: String? = null)

/** What is about to be sent to an agent: the whole list, or one command. */
data class RecordSend(
    val rows: List<RecordRow>,
    val one: Boolean,
    val message: String,
    val sending: Boolean = false,
    val error: String? = null,
)

/** It lives in memory only: commands are never written to the device. */
data class RecordState(
    val open: Boolean = false,
    val filter: RecordFilter = RecordFilter(),
    val loading: Boolean = false,
    val record: RequestRecord? = null,
    /** An older koined keeps none. */
    val unsupported: Boolean = false,
    val error: String? = null,
    val readers: List<RecordReader> = emptyList(),
    val busy: Boolean = false,
    val notice: RecordNotice? = null,
    val send: RecordSend? = null,
)

/** The requests to confirm, looked back at: clear them, or have an agent make them stop. */
class RecordController(
    private val context: Context,
    private val api: KoineApi,
    scope: CoroutineScope,
    private val state: () -> RecordState,
    private val cards: () -> Map<String, AgentCard>,
    private val describe: (ApiError) -> String,
    private val onUnauthorized: () -> Unit,
    /** Clearing also takes off what nobody answered. */
    private val onCleared: () -> Unit,
    private val onSent: (agent: String) -> Unit,
    private val update: ((RecordState) -> RecordState) -> Unit,
) {
    private val jobs = SupervisorJob(scope.coroutineContext[Job])
    private val scope = CoroutineScope(scope.coroutineContext + jobs)
    private var reading: Job? = null

    /** The session ended, or the screen closed: nothing of it stays. */
    fun reset() {
        jobs.cancelChildren()
        update { RecordState() }
    }

    fun open() {
        update { RecordState(open = true) }
        load()
    }

    fun load() = read(0)

    /** One event comes with each answer. */
    fun loadSoon() {
        if (state().open) read(500)
    }

    fun show(filter: RecordFilter) {
        // While a search is being typed, it is not asked at every letter.
        val typing = filter.search != state().filter.search
        update { it.copy(filter = filter) }
        read(if (typing) 400 else 0)
    }

    fun dismissNotice() = update { it.copy(notice = null) }

    fun clearAll() {
        val now = state()
        val record = now.record ?: return
        clear(RecordLogic.clearAll(record, now.filter), R.string.record_cleared)
    }

    fun done(row: RecordRow) {
        val record = state().record ?: return
        clear(RecordLogic.clearRow(record, row), R.string.record_done)
    }

    fun undo(id: String) = act {
        when (val res = api.undoClearRequests(id)) {
            is ApiResult.Success -> {
                say(R.string.record_undone)
                changed()
            }
            is ApiResult.Failure -> failed(res.error)
        }
    }

    fun removeReader(agent: String) = act {
        when (val res = api.removeRecordReader(agent)) {
            is ApiResult.Success -> {
                say(context.getString(R.string.record_reader_removed, name(agent)))
                readReaders()
            }
            is ApiResult.Failure -> failed(res.error)
        }
    }

    fun prepare(rows: List<RecordRow>, one: Boolean) {
        if (rows.isEmpty()) return
        update { it.copy(send = RecordSend(rows, one, RecordLogic.message(rows, one))) }
    }

    fun cancelSend() {
        if (state().send?.sending != true) update { it.copy(send = null) }
    }

    fun send(to: String, message: String) {
        val now = state()
        val send = now.send ?: return
        val record = now.record ?: return
        if (send.sending || message.isBlank()) return
        update { it.copy(send = send.copy(message = message, sending = true, error = null)) }
        scope.launch {
            val names = cards()
            val request = withContext(Dispatchers.Default) {
                FixRequest(
                    to = to,
                    text = message.trim(),
                    // As the panel: a list sent to be read marks none as asked to be fixed.
                    ids = if (send.one) send.rows.flatMap { r -> r.times.map { it.id } }.take(RecordLogic.MAX_IDS) else emptyList(),
                    file = LogFile(
                        name = "requests-${LocalDate.now()}.md",
                        text = RecordLogic.log(
                            send.rows,
                            if (send.one) record.copy(moreRows = 0) else record,
                            { id -> nameOf(id, names) },
                        ),
                    ),
                )
            }
            when (val res = api.fixRequests(request)) {
                is ApiResult.Success -> {
                    // Whoever left the screen meanwhile is not taken out of where they are.
                    val here = state().send != null
                    update { RecordState() }
                    if (here) onSent(to)
                }
                is ApiResult.Failure -> {
                    val error = res.error
                    if (error is ApiError.Unauthorized) return@launch onUnauthorized()
                    val why = when (error) {
                        // koined says how much it is and what to do; a proxy on the way says nothing of use.
                        is ApiError.PayloadTooLarge -> error.message.takeIf { it.length > 40 }
                            ?: context.getString(R.string.record_too_large)
                        is ApiError.Conflict -> error.message
                        else -> describe(error)
                    }
                    update { it.copy(send = it.send?.copy(sending = false, error = why)) }
                }
            }
        }
    }

    private fun clear(request: ClearRequest, done: Int) = act {
        when (val res = api.clearRequests(request)) {
            is ApiResult.Success -> {
                update { it.copy(notice = RecordNotice(context.getString(done), undo = res.value.id)) }
                changed()
            }
            is ApiResult.Failure -> failed(res.error)
        }
    }

    private suspend fun changed() {
        onCleared()
        reading?.cancel()
        fetch()
    }

    private fun act(block: suspend () -> Unit) {
        if (state().busy) return
        update { it.copy(busy = true, notice = null) }
        scope.launch {
            try {
                block()
            } finally {
                update { it.copy(busy = false) }
            }
        }
    }

    private fun read(afterMs: Long) {
        reading?.cancel()
        reading = scope.launch {
            delay(afterMs)
            fetch()
            readReaders()
        }
    }

    private suspend fun fetch() {
        val filter = state().filter
        update { it.copy(loading = true) }
        when (val res = api.fetchRequests(filter)) {
            is ApiResult.Success -> update {
                if (it.filter != filter) it else it.copy(loading = false, record = res.value, error = null, unsupported = false)
            }
            is ApiResult.Failure -> when (res.error) {
                is ApiError.Unauthorized -> onUnauthorized()
                is ApiError.NotFound -> update { it.copy(loading = false, unsupported = true, record = null) }
                else -> update { it.copy(loading = false, error = describe(res.error)) }
            }
        }
    }

    private suspend fun readReaders() {
        // It is extra: the list says what fails.
        (api.fetchRecordReaders() as? ApiResult.Success)?.let { res -> update { it.copy(readers = res.value.readers) } }
    }

    private fun failed(error: ApiError) {
        if (error is ApiError.Unauthorized) return onUnauthorized()
        update { it.copy(notice = RecordNotice(describe(error), isError = true)) }
    }

    private fun say(text: Int) = say(context.getString(text))
    private fun say(text: String) = update { it.copy(notice = RecordNotice(text)) }
    private fun name(id: String) = nameOf(id, cards())
}

internal fun nameOf(id: String, cards: Map<String, AgentCard>): String = cards[id]?.displayName ?: id.substringAfter(':', id)
