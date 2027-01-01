package dev.koine.android.ui.groups

import android.content.Context
import dev.koine.android.R
import dev.koine.android.data.groups.GroupOpenLogic
import dev.koine.android.data.groups.OfflineMember
import dev.koine.android.data.launch.FrequentLogic
import dev.koine.android.data.launch.LaunchLogic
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

data class GroupOpenState(
    /** The group whose members these are. */
    val groupId: String? = null,
    val groupName: String = "",
    /** koined can say who is offline and how to open them: older ones cannot. */
    val supported: Boolean = false,
    /** The screen is open. */
    val open: Boolean = false,
    val loading: Boolean = false,
    val offline: List<OfflineMember>? = null,
    val chosen: Set<String> = emptySet(),
    val firstMessage: String = "",
    val sending: Boolean = false,
    /** Those asked for: from then on the screen says how each goes. */
    val asked: Set<String> = emptySet(),
    val refused: Map<String, String> = emptyMap(),
    /** Enough time has gone by for the rest to have connected. */
    val late: Boolean = false,
    val error: String? = null,
)

/** Opens at once the sessions of a group's agents that are not connected. */
class GroupOpenController(
    private val context: Context,
    private val api: KoineApi,
    scope: CoroutineScope,
    private val state: () -> GroupOpenState,
    private val describe: (ApiError) -> String,
    private val onUnauthorized: () -> Unit,
    private val say: (String) -> Unit,
    private val update: ((GroupOpenState) -> GroupOpenState) -> Unit,
) {
    private val jobs = SupervisorJob(scope.coroutineContext[Job])
    private val scope = CoroutineScope(scope.coroutineContext + jobs)
    private var reading: Job? = null
    private var waiting: Job? = null

    /** Who each command opens, also once the screen is closed. */
    private val commands = recent<OfflineMember>()

    /** What launchers refused, by the command it answers: it may come before koined's own answer. */
    private val refusals = recent<String>()

    fun reset() {
        jobs.cancelChildren()
        commands.clear()
        refusals.clear()
        update { GroupOpenState() }
    }

    /** With the group's details: whether to offer it at all. */
    fun look(groupId: String, groupName: String) {
        if (state().sending) return
        update { GroupOpenState(groupId = groupId, groupName = groupName) }
        load()
    }

    fun open() {
        if (state().groupId == null) return
        update { GroupOpenState(groupId = it.groupId, groupName = it.groupName, supported = it.supported, open = true) }
        load()
    }

    /** What was asked for goes on, and a refusal is still told. */
    fun close() {
        waiting?.cancel()
        update { GroupOpenState(groupId = it.groupId, groupName = it.groupName, supported = it.supported, sending = it.sending) }
        if (!state().sending) load()
    }

    fun load() {
        val group = state().groupId ?: return
        if (state().asked.isNotEmpty() || state().sending) return
        reading?.cancel()
        update { it.copy(loading = true, error = null) }
        reading = scope.launch {
            val res = api.fetchGroupSessions(group)
            when (res) {
                is ApiResult.Success -> update { s ->
                    val offline = GroupOpenLogic.ordered(res.value.offline)
                    val ready = offline.filter { it.ready }.mapTo(mutableSetOf()) { it.agent }
                    val before = s.offline?.filter { it.ready }?.mapTo(mutableSetOf()) { it.agent }.orEmpty()
                    // Reading again keeps those taken off.
                    s.copy(loading = false, supported = true, offline = offline, chosen = ready - (before - s.chosen))
                }
                is ApiResult.Failure -> when (res.error) {
                    is ApiError.Unauthorized -> onUnauthorized()
                    is ApiError.NotFound -> update { it.copy(loading = false, supported = false, offline = null, error = describe(res.error)) }
                    else -> update { it.copy(loading = false, error = describe(res.error)) }
                }
            }
        }
    }

    fun choose(agent: String, on: Boolean) {
        if (!state().sending) update { it.copy(chosen = if (on) it.chosen + agent else it.chosen - agent) }
    }

    fun write(text: String) = update { it.copy(firstMessage = text.take(GroupOpenLogic.FIRST_MESSAGE_MAX)) }

    fun send() {
        val now = state()
        val group = now.groupId ?: return
        val members = now.offline.orEmpty().filter { it.agent in now.chosen }
        if (members.isEmpty() || now.sending || now.asked.isNotEmpty()) return
        reading?.cancel()
        update { it.copy(sending = true, loading = false, error = null) }
        scope.launch {
            val res = api.openGroupSessions(group, GroupOpenLogic.request(members.map { it.agent }, now.firstMessage))
            when (res) {
                is ApiResult.Success -> {
                    val refused = res.value.failed.associate { it.agent to it.error }.toMutableMap()
                    for (one in res.value.opened) {
                        val member = members.firstOrNull { it.agent == one.agent } ?: continue
                        commands[one.command] = member
                        refusals.remove(one.command)?.let { refused[one.agent] = it }
                    }
                    if (state().open && state().groupId == group) {
                        update { it.copy(sending = false, asked = members.mapTo(mutableSetOf()) { m -> m.agent }, refused = refused, firstMessage = "") }
                        waiting?.cancel()
                        waiting = scope.launch {
                            delay(LaunchLogic.OPEN_TIMEOUT_MS)
                            update { it.copy(late = true) }
                        }
                    } else {
                        update { it.copy(sending = false) }
                        if (refused.isNotEmpty()) say(refused.map { (agent, why) -> notOpened(members.first { it.agent == agent }, why) }.joinToString("\n"))
                    }
                }
                is ApiResult.Failure -> {
                    update { it.copy(sending = false) }
                    when {
                        res.error is ApiError.Unauthorized -> onUnauthorized()
                        state().open -> update { it.copy(error = describe(res.error)) }
                        else -> say(describe(res.error))
                    }
                }
            }
        }
    }

    fun onMessage(message: ChatMessage) {
        val command = message.inReplyTo ?: return
        if (message.direction != "received") return
        val why = FrequentLogic.refusal(message.text) ?: return
        val member = commands[command]
        when {
            member == null -> refusals[command] = why
            member.agent in state().asked -> update { it.copy(refused = it.refused + (member.agent to why)) }
            else -> say(notOpened(member, why))
        }
    }

    private fun notOpened(member: OfflineMember, why: String) =
        context.getString(R.string.group_open_refused_one, member.shownName, why)

    private fun <T> recent() = object : LinkedHashMap<String, T>() {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, T>) = size > 200
    }
}
