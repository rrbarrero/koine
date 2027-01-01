package dev.koine.android.data.launch

import dev.koine.android.data.model.LauncherInfo
import dev.koine.android.data.model.LauncherSession
import java.time.Instant
import kotlinx.serialization.Serializable

/** A folder and client the operator opens often (contract 4.1). */
@Serializable
data class FrequentSpot(
    val launcher: String,
    val host: String = "",
    val client: String,
    val project: String,
    val name: String = "",
    val agent: String? = null,
    val online: Boolean = false,
    val session: LauncherSession? = null,
    val pinned: Boolean = false,
    val opened: Int = 0,
) {
    val key: String get() = "$launcher $client $project"
}

@Serializable
data class FrequentSessions(
    val spots: List<FrequentSpot> = emptyList(),
    /** Only while there are less than two weeks of history. */
    val since: String? = null,
    /** Nothing has been opened yet. */
    val counting: Boolean = false,
)

@Serializable
data class FrequentChange(
    val launcher: String,
    val client: String,
    val project: String,
    val pinned: Boolean? = null,
    val hidden: Boolean? = null,
)

/** What the sessions form opens with. */
data class SessionPrefill(val launcher: String, val client: String, val project: String)

/** Where a tap on a session that is already open leads. */
sealed interface SpotTarget {
    data class Terminal(val launcher: String, val session: String) : SpotTarget
    data class Chat(val agent: String) : SpotTarget
}

object FrequentLogic {

    /** Shown before "N more": who is connected must stay in view. */
    const val ROOM = 4

    private const val NOT_DONE = "Not done:"

    fun projectName(project: String): String =
        project.trimEnd('/', '\\').substringAfterLast('/').substringAfterLast('\\').ifEmpty { project }

    fun machine(spot: FrequentSpot, hostLabels: Map<String, String>): String =
        hostLabels[spot.host]?.trim()?.ifEmpty { null } ?: spot.host.ifBlank { spot.launcher.substringAfter(':') }

    /** Its terminal if the launcher lets it be seen, else its chat; null when neither can be opened. */
    fun targetOf(spot: FrequentSpot, launchers: List<LauncherInfo>): SpotTarget? {
        val session = spot.session ?: return null
        val launcher = launchers.firstOrNull { it.id == spot.launcher }
        val shown = launcher?.terminal == "view" || launcher?.terminal == "control"
        if (launcher != null && shown && launcher.sessions.any { it.name == session.name }) {
            return SpotTarget.Terminal(launcher.id, session.name)
        }
        return spot.agent?.let { SpotTarget.Chat(it) }
    }

    /** The one a tap opened: not among those of [before], whatever the clocks say. */
    fun newSession(spot: FrequentSpot, launchers: List<LauncherInfo>, before: Set<String>): LauncherSession? =
        launchers.firstOrNull { it.id == spot.launcher }?.sessions?.firstOrNull {
            it.client == spot.client && it.project == spot.project && it.name !in before
        }

    /** Why the launcher refused, or null if [reply] is no refusal. */
    fun refusal(reply: String): String? =
        reply.trim().takeIf { it.startsWith(NOT_DONE, ignoreCase = true) }?.drop(NOT_DONE.length)?.trim()

    fun openMinutes(startedAt: String, nowMs: Long): Long? =
        runCatching { ((nowMs - Instant.parse(startedAt).toEpochMilli()) / 60_000).coerceAtLeast(0) }.getOrNull()

    /**
     * The launchers as the form offers them for [prefill]: with its client and folder,
     * so that a folder the launcher no longer lists is not changed for another one.
     */
    fun offering(launchers: List<LauncherInfo>, prefill: SessionPrefill?): List<LauncherInfo> =
        if (prefill == null) launchers else launchers.map {
            if (it.id != prefill.launcher) it
            else it.copy(
                clients = (it.clients + prefill.client).distinct(),
                projects = (listOf(prefill.project) + it.projects).distinct(),
            )
        }
}
