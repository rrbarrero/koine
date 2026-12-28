package dev.koine.android.data.chats

import dev.koine.android.data.model.AgentConversationSummary
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.ConversationsActivityResponse
import dev.koine.android.data.model.FavoriteItem
import dev.koine.android.data.model.GroupConversationSummary
import java.time.Instant

/**
 * Pure, immutable state for conversations summaries and shared favorites synchronization.
 * Isolates all concurrency/ordering invariants from Android/ViewModel so every race
 * condition is deterministically unit-testable.
 */
data class ChatSyncState(
    val sessionGeneration: Long = 0L,
    val agentSummaries: List<AgentConversationSummary> = emptyList(),
    val groupSummaries: List<GroupConversationSummary> = emptyList(),
    val favoritesSupported: Boolean = false,
    val serverFavorites: Set<String> = emptySet(),
    val favoriteIntents: Map<String, Boolean> = emptyMap(),
    val favoritesEpoch: Long = 0L,
    val conversationsRequestSeq: Long = 0L,
    val lastAppliedConversationsSeq: Long = 0L,
) {
    val visibleFavorites: Set<String>
        get() = if (!favoritesSupported) {
            emptySet()
        } else {
            ChatSyncLogic.computeVisibleFavorites(serverFavorites, favoriteIntents)
        }
}

data class ConversationsFetchToken(
    val sessionGeneration: Long,
    val requestSeq: Long,
    val startFavoritesEpoch: Long,
    val startedAtMs: Long,
)

object ChatSyncLogic {

    fun computeVisibleFavorites(
        serverFavorites: Set<String>,
        intents: Map<String, Boolean>,
    ): Set<String> {
        if (intents.isEmpty()) return serverFavorites
        val result = serverFavorites.toMutableSet()
        for ((key, on) in intents) {
            if (on) result.add(key) else result.remove(key)
        }
        return result
    }

    /**
     * Resets all session-scoped sync state (called on logout or session expiration)
     * and bumps sessionGeneration so any in-flight responses from the previous session
     * are ignored.
     */
    fun resetForSessionEnd(state: ChatSyncState): ChatSyncState {
        return ChatSyncState(sessionGeneration = state.sessionGeneration + 1L)
    }

    /**
     * Starts a GET /conversations request and returns the updated state + token.
     */
    fun beginConversationsFetch(
        state: ChatSyncState,
        nowMs: Long = System.currentTimeMillis(),
    ): Pair<ChatSyncState, ConversationsFetchToken> {
        val nextSeq = state.conversationsRequestSeq + 1L
        val nextState = state.copy(conversationsRequestSeq = nextSeq)
        val token = ConversationsFetchToken(
            sessionGeneration = state.sessionGeneration,
            requestSeq = nextSeq,
            startFavoritesEpoch = state.favoritesEpoch,
            startedAtMs = nowMs,
        )
        return nextState to token
    }

    /**
     * Applies a GET /conversations response while preserving concurrency invariants:
     * - Ignores responses from an older sessionGeneration.
     * - Ignores out-of-order responses older than lastAppliedConversationsSeq (Bug 2).
     * - Merges per-chat summaries keeping whichever Instant is newer so SSE messages
     *   received while GET was in flight are never overwritten (Bug 2).
     * - Ignores GET's favorites list if an SSE `favorites` or confirmed local PUT/DELETE
     *   advanced favoritesEpoch while the GET was in flight (Bug 1).
     */
    fun applyConversationsResponse(
        state: ChatSyncState,
        token: ConversationsFetchToken,
        response: ConversationsActivityResponse,
    ): ChatSyncState {
        if (token.sessionGeneration != state.sessionGeneration) return state
        if (token.requestSeq < state.lastAppliedConversationsSeq) return state

        val mergedAgents = mergeAgentSummaries(
            existing = state.agentSummaries,
            incoming = response.agents,
            fetchStartedAtMs = token.startedAtMs,
        )
        val mergedGroups = mergeGroupSummaries(
            existing = state.groupSummaries,
            incoming = response.groups,
            fetchStartedAtMs = token.startedAtMs,
        )

        val serverFavs = response.favorites
        val (supported, nextServerFavorites) = when {
            serverFavs == null -> false to emptySet()
            state.favoritesEpoch != token.startFavoritesEpoch -> {
                // Newer SSE favorites or confirmed local toggle happened while GET was in flight.
                true to state.serverFavorites
            }
            else -> true to serverFavs.map { it.key }.toSet()
        }

        return state.copy(
            agentSummaries = mergedAgents,
            groupSummaries = mergedGroups,
            favoritesSupported = supported,
            serverFavorites = nextServerFavorites,
            lastAppliedConversationsSeq = token.requestSeq,
        )
    }

    /**
     * Applies an SSE `favorites` event: replaces serverFavorites and advances favoritesEpoch.
     */
    fun applySseFavorites(
        state: ChatSyncState,
        items: List<FavoriteItem>,
    ): ChatSyncState {
        return state.copy(
            favoritesSupported = true,
            serverFavorites = items.map { it.key }.toSet(),
            favoritesEpoch = state.favoritesEpoch + 1L,
        )
    }

    /**
     * Records an optimistic favorite toggle in favoriteIntents.
     * Returns updated state and the target boolean (`nextOn`).
     */
    fun beginFavoriteToggle(
        state: ChatSyncState,
        key: String,
    ): Pair<ChatSyncState, Boolean> {
        val currentlyOn = key in state.visibleFavorites
        val nextOn = !currentlyOn
        return state.copy(favoriteIntents = state.favoriteIntents + (key to nextOn)) to nextOn
    }

    /**
     * Confirms a successful PUT/DELETE favorite mutation: updates authoritative
     * serverFavorites, advances favoritesEpoch (so in-flight GET /conversations won't
     * revert it), and clears the matching pending intent.
     */
    fun completeFavoriteToggleSuccess(
        state: ChatSyncState,
        sessionGeneration: Long,
        key: String,
        appliedOn: Boolean,
    ): ChatSyncState {
        if (sessionGeneration != state.sessionGeneration) return state
        val nextServer = if (appliedOn) state.serverFavorites + key else state.serverFavorites - key
        val nextIntents = if (state.favoriteIntents[key] == appliedOn) {
            state.favoriteIntents - key
        } else {
            state.favoriteIntents
        }
        return state.copy(
            serverFavorites = nextServer,
            favoriteIntents = nextIntents,
            favoritesEpoch = state.favoritesEpoch + 1L,
        )
    }

    /**
     * Handles a failed PUT/DELETE favorite mutation: removes only the matching pending
     * intent (falling back to serverFavorites + remaining intents; never mutating
     * serverFavorites directly, and caller reloads GET /conversations to reconcile).
     */
    fun completeFavoriteToggleFailure(
        state: ChatSyncState,
        sessionGeneration: Long,
        key: String,
        attemptedOn: Boolean,
    ): ChatSyncState {
        if (sessionGeneration != state.sessionGeneration) return state
        if (state.favoriteIntents[key] != attemptedOn) return state
        return state.copy(favoriteIntents = state.favoriteIntents - key)
    }

    /**
     * Extracts `<namespace>` and `<name>` for a group message.
     * `msg.group` from SSE carries only the group name; namespace comes from `msg.peer`
     * (which is always `<namespace>:<agent_id>`).
     */
    fun resolveGroupIdentity(msg: ChatMessage): Pair<String, String>? {
        val rawGroup = msg.group?.trim()?.takeIf { it.isNotEmpty() } ?: return null
        if (':' in rawGroup) {
            val ns = rawGroup.substringBefore(':')
            val name = rawGroup.substringAfter(':')
            if (ns.isNotBlank() && name.isNotBlank()) return ns to name
        }
        val nsFromPeer = msg.peer.substringBefore(':', "").takeIf { it.isNotBlank() && ':' in msg.peer }
        val nsFromFrom = msg.from.substringBefore(':', "").takeIf { it.isNotBlank() && ':' in msg.from }
        val ns = nsFromPeer ?: nsFromFrom ?: "default"
        return ns to rawGroup
    }

    /**
     * Upserts an agent summary comparing Instants (never strings).
     * If existing.lastAt is strictly newer than incoming `at`, keeps existing lastAt/text/direction/from/files
     * untouched, while still counting unread if `incrementUnread` is true (Bug 4).
     */
    fun upsertAgentSummary(
        current: List<AgentConversationSummary>,
        peer: String,
        at: String,
        text: String,
        direction: String,
        from: String,
        filesCount: Int,
        incrementUnread: Boolean,
    ): List<AgentConversationSummary> {
        val list = current.toMutableList()
        val idx = list.indexOfFirst { it.peer == peer }
        if (idx >= 0) {
            val existing = list[idx]
            val existingMs = parseIsoMillis(existing.lastAt)
            val incomingMs = parseIsoMillis(at)
            val isOlder = existingMs != null && incomingMs != null && incomingMs < existingMs
            list[idx] = if (isOlder) {
                existing.copy(unread = if (incrementUnread) existing.unread + 1 else existing.unread)
            } else {
                existing.copy(
                    lastAt = at.ifBlank { existing.lastAt },
                    unread = if (incrementUnread) existing.unread + 1 else existing.unread,
                    lastText = text,
                    lastDirection = direction,
                    lastFrom = from,
                    lastFiles = filesCount,
                )
            }
        } else {
            list += AgentConversationSummary(
                peer = peer,
                lastAt = at,
                unread = if (incrementUnread) 1 else 0,
                lastText = text,
                lastDirection = direction,
                lastFrom = from,
                lastFiles = filesCount,
            )
        }
        return list
    }

    /**
     * Upserts a group summary matched strictly by full `<namespace>:<name>` (Bug 3),
     * comparing Instants so older messages never overwrite newer previews (Bug 4).
     */
    fun upsertGroupSummary(
        current: List<GroupConversationSummary>,
        namespace: String,
        name: String,
        at: String,
        text: String,
        direction: String,
        from: String,
        filesCount: Int,
        incrementUnread: Boolean,
    ): List<GroupConversationSummary> {
        val list = current.toMutableList()
        val groupId = "$namespace:$name"
        val idx = list.indexOfFirst { it.groupId == groupId }
        if (idx >= 0) {
            val existing = list[idx]
            val existingMs = parseIsoMillis(existing.lastAt)
            val incomingMs = parseIsoMillis(at)
            val isOlder = existingMs != null && incomingMs != null && incomingMs < existingMs
            list[idx] = if (isOlder) {
                existing.copy(unread = if (incrementUnread) existing.unread + 1 else existing.unread)
            } else {
                existing.copy(
                    lastAt = at.ifBlank { existing.lastAt },
                    unread = if (incrementUnread) existing.unread + 1 else existing.unread,
                    lastText = text,
                    lastDirection = direction,
                    lastFrom = from,
                    lastFiles = filesCount,
                )
            }
        } else {
            list += GroupConversationSummary(
                namespace = namespace,
                name = name,
                lastAt = at,
                unread = if (incrementUnread) 1 else 0,
                lastText = text,
                lastDirection = direction,
                lastFrom = from,
                lastFiles = filesCount,
            )
        }
        return list
    }

    private fun mergeAgentSummaries(
        existing: List<AgentConversationSummary>,
        incoming: List<AgentConversationSummary>,
        fetchStartedAtMs: Long,
    ): List<AgentConversationSummary> {
        val existingByPeer = existing.associateBy { it.peer }
        val result = mutableListOf<AgentConversationSummary>()
        val seen = HashSet<String>(incoming.size)

        for (inc in incoming) {
            seen.add(inc.peer)
            val prev = existingByPeer[inc.peer]
            if (prev != null && isStrictlyNewer(prev.lastAt, inc.lastAt)) {
                result += prev.copy(unread = maxOf(prev.unread, inc.unread))
            } else {
                result += inc
            }
        }
        // Preserve brand-new SSE chats that arrived after GET started.
        for (prev in existing) {
            if (prev.peer !in seen) {
                val prevMs = parseIsoMillis(prev.lastAt)
                if (prevMs != null && prevMs >= fetchStartedAtMs) {
                    result += prev
                }
            }
        }
        return result
    }

    private fun mergeGroupSummaries(
        existing: List<GroupConversationSummary>,
        incoming: List<GroupConversationSummary>,
        fetchStartedAtMs: Long,
    ): List<GroupConversationSummary> {
        val existingById = existing.associateBy { it.groupId }
        val result = mutableListOf<GroupConversationSummary>()
        val seen = HashSet<String>(incoming.size)

        for (inc in incoming) {
            seen.add(inc.groupId)
            val prev = existingById[inc.groupId]
            if (prev != null && isStrictlyNewer(prev.lastAt, inc.lastAt)) {
                result += prev.copy(unread = maxOf(prev.unread, inc.unread))
            } else {
                result += inc
            }
        }
        for (prev in existing) {
            if (prev.groupId !in seen) {
                val prevMs = parseIsoMillis(prev.lastAt)
                if (prevMs != null && prevMs >= fetchStartedAtMs) {
                    result += prev
                }
            }
        }
        return result
    }

    private fun isStrictlyNewer(candidateIso: String, baselineIso: String): Boolean {
        val candMs = parseIsoMillis(candidateIso) ?: return false
        val baseMs = parseIsoMillis(baselineIso) ?: return true
        return candMs > baseMs
    }

    internal fun parseIsoMillis(iso: String?): Long? {
        if (iso.isNullOrBlank()) return null
        return runCatching { Instant.parse(iso).toEpochMilli() }.getOrNull()
    }
}
