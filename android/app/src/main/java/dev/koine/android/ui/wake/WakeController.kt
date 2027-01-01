package dev.koine.android.ui.wake

import android.content.Context
import dev.koine.android.R
import dev.koine.android.data.launch.FrequentLogic
import dev.koine.android.data.launch.Sleeping
import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.network.KoineApi
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancelChildren
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** Wakes an OpenCode agent that is asleep: it connects by itself. */
class WakeController(
    private val context: Context,
    private val api: KoineApi,
    scope: CoroutineScope,
    private val sleeping: (agent: String) -> Sleeping?,
    private val isOnline: (agent: String) -> Boolean,
    private val describe: (ApiError) -> String,
    private val onUnauthorized: () -> Unit,
    private val say: (String) -> Unit,
    /** Those asked to wake that have yet to connect. */
    private val update: (Set<String>) -> Unit,
) {
    private val jobs = SupervisorJob(scope.coroutineContext[Job])
    private val scope = CoroutineScope(scope.coroutineContext + jobs)
    private val waking = mutableMapOf<String, Job>()

    /** What launchers refused, by the command it answers: it may come before koined's own answer. */
    private val refusals = object : LinkedHashMap<String, String>() {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, String>) = size > 50
    }

    fun reset() {
        jobs.cancelChildren()
        waking.clear()
        refusals.clear()
        update(emptySet())
    }

    fun onMessage(message: ChatMessage) {
        val command = message.inReplyTo ?: return
        if (message.direction != "received") return
        FrequentLogic.refusal(message.text)?.let { refusals[command] = it }
    }

    fun wake(agent: String, name: String) {
        val at = sleeping(agent) ?: return
        if (agent in waking || !at.canWake) return
        waking[agent] = scope.launch {
            val problem = attempt(agent, at)
            waking -= agent
            update(waking.keys.toSet())
            when (problem) {
                null -> Unit
                is Problem.Said -> say(context.getString(R.string.wake_failed, name, problem.why))
                Problem.Late -> say(context.getString(R.string.wake_late, name))
                Problem.SignedOut -> onUnauthorized()
            }
        }
        update(waking.keys.toSet())
    }

    private sealed interface Problem {
        data class Said(val why: String) : Problem
        data object Late : Problem
        data object SignedOut : Problem
    }

    /** Null once it is connected. */
    private suspend fun attempt(agent: String, at: Sleeping): Problem? {
        val sent = when (val res = api.wakeLauncherSession(at.launcher.id, at.session.name)) {
            is ApiResult.Success -> res.value
            is ApiResult.Failure ->
                return if (res.error is ApiError.Unauthorized) Problem.SignedOut else Problem.Said(describe(res.error))
        }
        repeat(WAIT_SECONDS * 2) {
            if (isOnline(agent)) return null
            refusals.remove(sent.id)?.let { return Problem.Said(it) }
            delay(500)
        }
        return Problem.Late
    }

    private companion object {
        const val WAIT_SECONDS = 60
    }
}
