package dev.koine.android.ui.frequent

import android.content.Context
import dev.koine.android.R
import dev.koine.android.data.launch.FrequentChange
import dev.koine.android.data.launch.FrequentLogic
import dev.koine.android.data.launch.FrequentSessions
import dev.koine.android.data.launch.FrequentSpot
import dev.koine.android.data.launch.LaunchLogic
import dev.koine.android.data.launch.SpotTarget
import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.LauncherInfo
import dev.koine.android.data.network.KoineApi
import dev.koine.android.ui.components.resolveClientIconKind
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancelChildren
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** [closes]: the spot whose new session the notice can still close. */
data class FrequentNotice(
    val text: String,
    val isError: Boolean = false,
    val closes: String? = null,
    val lasting: Boolean = false,
)

data class FrequentState(
    /** Null until known, and with a koined that has none. */
    val sessions: FrequentSessions? = null,
    /** Spots with a tap under way: not to be tapped again. */
    val busy: Set<String> = emptySet(),
    /** Of those, the ones whose session is being opened. */
    val opening: Set<String> = emptySet(),
    val notice: FrequentNotice? = null,
    val target: SpotTarget? = null,
)

/** The sessions opened most: one tap opens one, or goes to it if it is open. */
class FrequentController(
    private val context: Context,
    private val api: KoineApi,
    scope: CoroutineScope,
    private val hostLabels: () -> Map<String, String>,
    private val onLaunchers: (List<LauncherInfo>) -> Unit,
    private val describe: (ApiError) -> String,
    private val onUnauthorized: () -> Unit,
    private val update: ((FrequentState) -> FrequentState) -> Unit,
) {
    private class Opened(val spot: FrequentSpot, val before: Set<String>, val watch: Job)

    private val jobs = SupervisorJob(scope.coroutineContext[Job])
    private val scope = CoroutineScope(scope.coroutineContext + jobs)
    private val opened = mutableMapOf<String, Opened>()
    private val busy = mutableSetOf<String>()

    /** What launchers refused, by the command it answers: it may come before the command's own id. */
    private val refusals = object : LinkedHashMap<String, String>() {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, String>) = size > 50
    }
    private var reload: Job? = null

    /** The session ended: nothing under way may write into the next one. */
    fun reset() {
        jobs.cancelChildren()
        opened.clear()
        busy.clear()
        refusals.clear()
        update { FrequentState() }
    }

    fun load() {
        reload?.cancel()
        reload = scope.launch { fetch() }
    }

    /** Cards change in bursts. */
    fun loadSoon() {
        reload?.cancel()
        reload = scope.launch {
            delay(800)
            fetch()
        }
    }

    fun onMessage(message: ChatMessage) {
        val command = message.inReplyTo ?: return
        if (message.direction != "received") return
        FrequentLogic.refusal(message.text)?.let { refusals[command] = it }
    }

    fun dismissNotice() = update { it.copy(notice = null) }

    fun targetReached() = update { it.copy(target = null) }

    fun change(spot: FrequentSpot, pinned: Boolean? = null, hidden: Boolean? = null) {
        scope.launch {
            val change = FrequentChange(spot.launcher, spot.client, spot.project, pinned, hidden)
            when (val res = api.changeFrequent(change)) {
                is ApiResult.Success -> fetch()
                is ApiResult.Failure -> failed(res.error, null)
            }
        }
    }

    fun tap(shown: FrequentSpot) {
        val key = shown.key
        if (!busy.add(key)) return
        update { it.copy(busy = it.busy + key, notice = null) }
        scope.launch {
            // What is on the screen may be old: a second session must not be opened by mistake.
            val fresh = fetch()
            val launchers = launchers()
            if (fresh == null || launchers == null) return@launch release(key)
            val spot = fresh.spots.firstOrNull { it.key == key } ?: shown
            val target = FrequentLogic.targetOf(spot, launchers)
            when {
                target != null -> {
                    release(key)
                    update { it.copy(target = target) }
                }
                spot.session != null -> {
                    release(key)
                    say(context.getString(R.string.frequent_open_unseen, name(spot)))
                }
                !spot.online -> {
                    release(key)
                    say(context.getString(R.string.frequent_offline, machine(spot)), isError = true)
                }
                else -> open(spot, launchers)
            }
        }
    }

    private suspend fun open(spot: FrequentSpot, launchers: List<LauncherInfo>) {
        val key = spot.key
        val before = launchers.firstOrNull { it.id == spot.launcher }?.sessions.orEmpty().mapTo(mutableSetOf()) { it.name }
        update { it.copy(opening = it.opening + key) }
        val sent = when (val res = api.startLauncherSession(spot.launcher, spot.client, spot.project)) {
            is ApiResult.Success -> res.value
            is ApiResult.Failure -> {
                release(key)
                failed(res.error, spot)
                return
            }
        }
        val where = arrayOf(client(spot), FrequentLogic.projectName(spot.project), machine(spot))
        say(context.getString(R.string.frequent_opening, *where), closes = key, lasting = true)
        val watch = scope.launch {
            val until = System.currentTimeMillis() + LaunchLogic.OPEN_TIMEOUT_MS
            while (System.currentTimeMillis() < until) {
                delay(1_000)
                val refused = refusals.remove(sent.id)
                if (refused != null) {
                    finish(key)
                    say(context.getString(R.string.frequent_refused, name(spot), refused), isError = true)
                    return@launch
                }
                val now = launchers(quiet = true) ?: continue
                if (FrequentLogic.newSession(spot, now, before) != null) {
                    release(key)
                    fetch()
                    say(context.getString(R.string.frequent_opened, *where), closes = key)
                    return@launch
                }
            }
            finish(key)
            say(context.getString(R.string.frequent_no_answer, machine(spot)), isError = true)
        }
        opened[key] = Opened(spot, before, watch)
    }

    /** A wrong tap is cheap: closes the session it opened, once its launcher lists it. */
    fun close(key: String) {
        val one = opened.remove(key) ?: return
        one.watch.cancel()
        busy += key
        update { it.copy(busy = it.busy + key, opening = it.opening - key) }
        say(context.getString(R.string.frequent_closing), lasting = true)
        scope.launch {
            var closing: String? = null
            repeat(CLOSE_TRIES) {
                val now = launchers(quiet = true)
                val session = now?.let { FrequentLogic.newSession(one.spot, it, one.before) }
                when {
                    now == null -> Unit
                    closing != null && session == null -> {
                        release(key)
                        fetch()
                        say(context.getString(R.string.frequent_closed, FrequentLogic.projectName(one.spot.project), machine(one.spot)))
                        return@launch
                    }
                    closing == null && session != null -> {
                        val res = api.closeLauncherSession(one.spot.launcher, session.name)
                        val error = (res as? ApiResult.Failure)?.error
                        if (error != null && error !is ApiError.NotFound) {
                            release(key)
                            failed(error, null)
                            return@launch
                        }
                        closing = session.name
                    }
                }
                delay(1_000)
            }
            release(key)
            fetch()
            say(
                context.getString(if (closing == null) R.string.frequent_nothing_to_close else R.string.frequent_not_closed),
                isError = true,
            )
        }
    }

    private suspend fun fetch(): FrequentSessions? = when (val res = api.fetchFrequent()) {
        is ApiResult.Success -> {
            update { it.copy(sessions = res.value) }
            res.value
        }
        is ApiResult.Failure -> {
            when (res.error) {
                is ApiError.NotFound -> update { it.copy(sessions = null) }
                is ApiError.Unauthorized -> onUnauthorized()
                // With a tap under way, it is said; a reload on its own keeps what there is.
                else -> if (busy.isNotEmpty()) failed(res.error, null)
            }
            null
        }
    }

    private suspend fun launchers(quiet: Boolean = false): List<LauncherInfo>? = when (val res = api.fetchLaunchers()) {
        is ApiResult.Success -> res.value.also(onLaunchers)
        is ApiResult.Failure -> {
            if (!quiet || res.error is ApiError.Unauthorized) failed(res.error, null)
            null
        }
    }

    private fun failed(error: ApiError, spot: FrequentSpot?) {
        if (error is ApiError.Unauthorized) return onUnauthorized()
        val why = describe(error)
        say(if (spot == null) why else context.getString(R.string.frequent_refused, name(spot), why), isError = true)
    }

    private fun say(text: String, isError: Boolean = false, closes: String? = null, lasting: Boolean = false) =
        update { it.copy(notice = FrequentNotice(text, isError, closes, lasting)) }

    private fun release(key: String) {
        busy -= key
        update { it.copy(busy = it.busy - key, opening = it.opening - key) }
    }

    private fun finish(key: String) {
        opened.remove(key)
        release(key)
    }

    private fun name(spot: FrequentSpot) = spot.name.ifBlank { FrequentLogic.projectName(spot.project) }
    private fun machine(spot: FrequentSpot) = FrequentLogic.machine(spot, hostLabels())
    private fun client(spot: FrequentSpot) = resolveClientIconKind(spot.client)?.displayName ?: spot.client

    private companion object {
        const val CLOSE_TRIES = 30
    }
}
