package dev.koine.android.data.norms

import dev.koine.android.data.model.AddNormRequest
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.data.model.Norm
import dev.koine.android.data.model.NormsOverview

/** One change to the norms. Undoing one is just another change (API contract 5.3). */
sealed interface NormChange {
    data class Add(val request: AddNormRequest) : NormChange
    data class Reword(val id: String, val text: String) : NormChange
    data class Delete(val id: String) : NormChange

    /** The norms as they were shown, so none is kept that has changed since. */
    data class Keep(val norms: List<Norm>) : NormChange
}

/** What the form is open for: a norm that exists, or a new one for one of [groups]. */
data class NormDraft(
    val groups: List<String>,
    val norm: Norm? = null,
    val text: String = norm?.text.orEmpty(),
    val source: String? = null,
    val fromAgent: String? = null,
)

enum class NormTextProblem { Empty, TooLong, Repeated }

object NormLogic {

    private val LINE_BREAKS = Regex("\\s*[\\r\\n]+\\s*")
    private val NOT_WORDS = Regex("[^\\p{L}\\p{N}]")

    /** A norm is a single line. */
    fun oneLine(text: String): String = text.replace(LINE_BREAKS, " ")

    /** The same rule, whatever its capitals and its punctuation. */
    fun same(a: String, b: String): Boolean {
        val key = a.lowercase().replace(NOT_WORDS, "")
        return a == b || (key.isNotEmpty() && key == b.lowercase().replace(NOT_WORDS, ""))
    }

    fun problemOf(text: String, overview: NormsOverview, group: String, normId: String?): NormTextProblem? {
        val clean = oneLine(text).trim()
        return when {
            clean.isEmpty() -> NormTextProblem.Empty
            clean.length > overview.maxLength -> NormTextProblem.TooLong
            overview.of(group).any { it.id != normId && same(it.text, clean) } -> NormTextProblem.Repeated
            else -> null
        }
    }

    /** What nobody has confirmed for a while, by group. */
    fun toReview(overview: NormsOverview?): List<Pair<String, List<Norm>>> {
        val ids = overview?.review.orEmpty().toSet()
        if (overview == null || ids.isEmpty()) return emptyList()
        return overview.groups
            .map { g -> g.group to g.norms.filter { it.id in ids } }
            .filter { it.second.isNotEmpty() }
    }

    /** The members of a group whose koine does not give them its norms yet. */
    fun membersWithout(group: GroupInfo, cards: Map<String, AgentCard>): List<AgentCard> =
        group.members.mapNotNull { cards["${group.namespace}:$it"] }.filter { !it.norms }

    /** The groups a message could give a norm to. */
    fun groupsFor(message: ChatMessage, groups: List<GroupInfo>): List<String> {
        val namespace = message.peer.substringBefore(':')
        val id = message.peer.substringAfter(':')
        return groups.filter { g ->
            g.namespace == namespace && if (message.group != null) g.name == message.group else id in g.members
        }.map { it.id }
    }

    /** The form for the words of [message]; an agent's stay marked as such. */
    fun draftFrom(message: ChatMessage, groups: List<String>): NormDraft = NormDraft(
        groups = groups,
        text = message.text.trim().replace(Regex("\\s+"), " "),
        source = message.id,
        fromAgent = if (message.isSent) {
            null
        } else {
            "${message.peer.substringBefore(':')}:${message.peers.firstOrNull() ?: message.peer.substringAfter(':')}"
        },
    )

    /** The change that saving the form makes. */
    fun changeOf(draft: NormDraft, text: String, group: String, replaces: String?): NormChange {
        val clean = oneLine(text).trim()
        val norm = draft.norm
        return when {
            norm == null -> NormChange.Add(
                AddNormRequest(
                    group = group,
                    text = clean,
                    replaces = replaces,
                    source = draft.source,
                    // Rewritten, the words are the operator's.
                    fromAgent = draft.fromAgent.takeIf { clean == draft.text },
                ),
            )
            clean == norm.text -> NormChange.Keep(listOf(norm))
            else -> NormChange.Reword(norm.id, clean)
        }
    }

    /** What takes [change] back, from the norms [before] it and the one it [saved]. */
    fun undoOf(change: NormChange, before: NormsOverview?, saved: Norm?): NormChange? {
        fun find(id: String?) = before?.groups?.firstNotNullOfOrNull { g ->
            g.norms.find { it.id == id }?.let { g.group to it }
        }
        fun addAgain(group: String, norm: Norm, replaces: String?) = NormChange.Add(
            AddNormRequest(group, norm.text, replaces, norm.source, norm.fromAgent),
        )
        return when (change) {
            is NormChange.Delete -> find(change.id)?.let { (group, norm) -> addAgain(group, norm, null) }
            is NormChange.Reword -> find(change.id)?.let { (_, norm) -> NormChange.Reword(norm.id, norm.text) }
            is NormChange.Keep -> null
            is NormChange.Add -> when {
                saved == null -> null
                change.request.replaces == null -> NormChange.Delete(saved.id)
                // Without the former norm, deleting the new one would lose it in silence.
                else -> find(change.request.replaces)?.let { (group, norm) -> addAgain(group, norm, saved.id) }
            }
        }
    }
}
