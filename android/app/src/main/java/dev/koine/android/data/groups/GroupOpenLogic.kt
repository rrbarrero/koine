package dev.koine.android.data.groups

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

/** A member that is not connected, and whether its session can be opened from here (contract 5.5). */
@Serializable
data class OfflineMember(
    /** With its namespace. */
    val agent: String,
    val name: String = "",
    /** These three are null when nobody knows where it runs. */
    val client: String? = null,
    val host: String? = null,
    val project: String? = null,
    val state: String = "",
) {
    val asleep: Boolean get() = state == "asleep"
    /** It can be opened from here; one asleep only wakes up. */
    val ready: Boolean get() = state == "ready" || asleep
    val shownName: String get() = name.ifBlank { agent.substringAfter(':') }
}

@Serializable
data class GroupSessionsResponse(val members: Int = 0, val offline: List<OfflineMember> = emptyList())

@Serializable
data class OpenGroupRequest(
    val agents: List<String>,
    @SerialName("first_message") val firstMessage: String? = null,
)

/** [command]: the id of the message to the launcher, which its refusal answers. */
@Serializable
data class OpenedMember(val agent: String, val launcher: String = "", val command: String = "")

@Serializable
data class NotOpenedMember(val agent: String, val error: String = "")

@Serializable
data class OpenGroupResponse(
    val opened: List<OpenedMember> = emptyList(),
    val failed: List<NotOpenedMember> = emptyList(),
)

/** How the opening of one member goes. */
sealed interface MemberOpening {
    data object Opening : MemberOpening
    data object Online : MemberOpening
    data object NoAnswer : MemberOpening
    data class Refused(val why: String) : MemberOpening
}

object GroupOpenLogic {

    /** koined takes no longer text. */
    const val FIRST_MESSAGE_MAX = 8_000

    /** Those that can be opened first, each part in the order koined gives. */
    fun ordered(offline: List<OfflineMember>): List<OfflineMember> = offline.sortedBy { !it.ready }

    fun request(chosen: Collection<String>, firstMessage: String): OpenGroupRequest =
        OpenGroupRequest(chosen.map { it.substringAfter(':') }, firstMessage.trim().ifEmpty { null })

    /** Who is connected counts more than what was said before. */
    fun opening(online: Boolean, refusal: String?, late: Boolean): MemberOpening = when {
        online -> MemberOpening.Online
        refusal != null -> MemberOpening.Refused(refusal)
        late -> MemberOpening.NoAnswer
        else -> MemberOpening.Opening
    }
}
