package dev.koine.android.data.chats

import dev.koine.android.data.model.AgentConversationSummary
import dev.koine.android.data.model.AskedQuestion
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.ConversationsActivityResponse
import dev.koine.android.data.model.FavoriteItem
import dev.koine.android.data.model.GroupConversationSummary
import java.time.Instant

data class LocalUnreadEvent(
    val seq: Long,
    val atIso: String,
)

/**
 * Pure, immutable state for conversations summaries and shared favorites synchronization.
 * Uses strictly monotonic local counters (no phone clock comparisons) so every race
 * condition is deterministically unit-testable and immune to clock skew.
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
    val messageSeq: Long = 0L,
    val lastMessageSeqByChat: Map<String, Long> = emptyMap(),
    val readSeqByChat: Map<String, Long> = emptyMap(),
    val unreadEventsByChat: Map<String, List<LocalUnreadEvent>> = emptyMap(),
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
    val startMessageSeq: Long,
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
     * Captures monotonic local counters (no phone clock).
     */
    fun beginConversationsFetch(
        state: ChatSyncState,
    ): Pair<ChatSyncState, ConversationsFetchToken> {
        val nextSeq = state.conversationsRequestSeq + 1L
        val nextState = state.copy(conversationsRequestSeq = nextSeq)
        val token = ConversationsFetchToken(
            sessionGeneration = state.sessionGeneration,
            requestSeq = nextSeq,
            startFavoritesEpoch = state.favoritesEpoch,
            startMessageSeq = state.messageSeq,
        )
        return nextState to token
    }

    /**
     * Applies a GET /conversations response while preserving concurrency invariants:
     * - Ignores responses from an older sessionGeneration.
     * - Ignores out-of-order responses older than lastAppliedConversationsSeq.
     * - Uses monotonic local `messageSeq` (never phone clock) to preserve chats and
     *   messages that arrived via SSE while GET was in flight.
     * - Computes unread as `GET.unread + postFetchUnreads` where each post-fetch unread
     *   has `seq > startMessageSeq` AND `atIso` strictly newer than `GET.lastAt` (avoiding
     *   double counting messages already included in GET).
     * - Ignores GET's favorites list if an SSE `favorites` or confirmed local PUT/DELETE
     *   advanced favoritesEpoch while the GET was in flight.
     */
    fun applyConversationsResponse(
        state: ChatSyncState,
        token: ConversationsFetchToken,
        response: ConversationsActivityResponse,
    ): ChatSyncState {
        if (token.sessionGeneration != state.sessionGeneration) return state
        if (token.requestSeq < state.lastAppliedConversationsSeq) return state

        val nextUnreadEvents = state.unreadEventsByChat.toMutableMap()

        val mergedAgents = mergeAgentSummaries(
            existing = state.agentSummaries,
            incoming = response.agents,
            lastMessageSeqByChat = state.lastMessageSeqByChat,
            readSeqByChat = state.readSeqByChat,
            unreadEventsByChat = nextUnreadEvents,
            startMessageSeq = token.startMessageSeq,
        )
        val mergedGroups = mergeGroupSummaries(
            existing = state.groupSummaries,
            incoming = response.groups,
            lastMessageSeqByChat = state.lastMessageSeqByChat,
            readSeqByChat = state.readSeqByChat,
            unreadEventsByChat = nextUnreadEvents,
            startMessageSeq = token.startMessageSeq,
        )

        val serverFavs = response.favorites
        val (supported, nextServerFavorites) = when {
            serverFavs == null -> false to emptySet()
            state.favoritesEpoch != token.startFavoritesEpoch -> {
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
            unreadEventsByChat = nextUnreadEvents,
        )
    }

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

    fun beginFavoriteToggle(
        state: ChatSyncState,
        key: String,
    ): Pair<ChatSyncState, Boolean> {
        val currentlyOn = key in state.visibleFavorites
        val nextOn = !currentlyOn
        return state.copy(favoriteIntents = state.favoriteIntents + (key to nextOn)) to nextOn
    }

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
     * Records an incoming SSE or locally sent agent message, advancing the monotonic
     * `messageSeq` counter and tracking unread events for accurate GET reconciliation.
     */
    fun recordAgentMessage(
        state: ChatSyncState,
        sessionGeneration: Long = state.sessionGeneration,
        peer: String,
        at: String,
        text: String,
        direction: String,
        from: String,
        filesCount: Int,
        incrementUnread: Boolean,
    ): ChatSyncState {
        if (sessionGeneration != state.sessionGeneration) return state
        val nextSeq = state.messageSeq + 1L
        val chatKey = "agent:$peer"
        val updatedSummaries = upsertAgentSummary(
            current = state.agentSummaries,
            peer = peer,
            at = at,
            text = text,
            direction = direction,
            from = from,
            filesCount = filesCount,
            incrementUnread = incrementUnread,
        )
        val nextUnreads = if (incrementUnread) {
            val existingEvents = state.unreadEventsByChat[chatKey].orEmpty()
            state.unreadEventsByChat + (chatKey to (existingEvents + LocalUnreadEvent(nextSeq, at)))
        } else {
            state.unreadEventsByChat
        }
        return state.copy(
            agentSummaries = updatedSummaries,
            messageSeq = nextSeq,
            lastMessageSeqByChat = state.lastMessageSeqByChat + (chatKey to nextSeq),
            unreadEventsByChat = nextUnreads,
        )
    }

    /**
     * Records an incoming SSE or locally sent group message, advancing the monotonic
     * `messageSeq` counter and tracking unread events for accurate GET reconciliation.
     */
    fun recordGroupMessage(
        state: ChatSyncState,
        sessionGeneration: Long = state.sessionGeneration,
        namespace: String,
        name: String,
        at: String,
        text: String,
        direction: String,
        from: String,
        filesCount: Int,
        incrementUnread: Boolean,
    ): ChatSyncState {
        if (sessionGeneration != state.sessionGeneration) return state
        val nextSeq = state.messageSeq + 1L
        val chatKey = "group:$namespace:$name"
        val updatedSummaries = upsertGroupSummary(
            current = state.groupSummaries,
            namespace = namespace,
            name = name,
            at = at,
            text = text,
            direction = direction,
            from = from,
            filesCount = filesCount,
            incrementUnread = incrementUnread,
        )
        val nextUnreads = if (incrementUnread) {
            val existingEvents = state.unreadEventsByChat[chatKey].orEmpty()
            state.unreadEventsByChat + (chatKey to (existingEvents + LocalUnreadEvent(nextSeq, at)))
        } else {
            state.unreadEventsByChat
        }
        return state.copy(
            groupSummaries = updatedSummaries,
            messageSeq = nextSeq,
            lastMessageSeqByChat = state.lastMessageSeqByChat + (chatKey to nextSeq),
            unreadEventsByChat = nextUnreads,
        )
    }

    /** A message that waits for an answer: the first one of its chat is the one shown. */
    fun recordQuestion(state: ChatSyncState, chatKey: String, asked: AskedQuestion): ChatSyncState = state.copy(
        agentSummaries = state.agentSummaries.map {
            if ("agent:${it.peer}" == chatKey) it.copy(questions = it.questions + 1, asked = it.asked ?: asked) else it
        },
        groupSummaries = state.groupSummaries.map {
            if ("group:${it.groupId}" == chatKey) it.copy(questions = it.questions + 1, asked = it.asked ?: asked) else it
        },
    )

    fun markAgentRead(state: ChatSyncState, peer: String): ChatSyncState {
        val chatKey = "agent:$peer"
        val nextSeq = state.messageSeq + 1L
        return state.copy(
            agentSummaries = state.agentSummaries.map {
                if (it.peer == peer) it.copy(unread = 0) else it
            },
            messageSeq = nextSeq,
            readSeqByChat = state.readSeqByChat + (chatKey to nextSeq),
            unreadEventsByChat = state.unreadEventsByChat - chatKey,
        )
    }

    fun markGroupRead(state: ChatSyncState, groupId: String): ChatSyncState {
        val chatKey = "group:$groupId"
        val nextSeq = state.messageSeq + 1L
        return state.copy(
            groupSummaries = state.groupSummaries.map {
                if (it.groupId == groupId) it.copy(unread = 0) else it
            },
            messageSeq = nextSeq,
            readSeqByChat = state.readSeqByChat + (chatKey to nextSeq),
            unreadEventsByChat = state.unreadEventsByChat - chatKey,
        )
    }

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
            val existingInstant = parseInstant(existing.lastAt)
            val incomingInstant = parseInstant(at)
            val isOlder = existingInstant != null && incomingInstant != null && incomingInstant.isBefore(existingInstant)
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
            val existingInstant = parseInstant(existing.lastAt)
            val incomingInstant = parseInstant(at)
            val isOlder = existingInstant != null && incomingInstant != null && incomingInstant.isBefore(existingInstant)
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
        lastMessageSeqByChat: Map<String, Long>,
        readSeqByChat: Map<String, Long>,
        unreadEventsByChat: MutableMap<String, List<LocalUnreadEvent>>,
        startMessageSeq: Long,
    ): List<AgentConversationSummary> {
        val existingByPeer = existing.associateBy { it.peer }
        val result = mutableListOf<AgentConversationSummary>()
        val seen = HashSet<String>(incoming.size)

        for (inc in incoming) {
            seen.add(inc.peer)
            val chatKey = "agent:${inc.peer}"
            val prev = existingByPeer[inc.peer]
            val chatSeq = lastMessageSeqByChat[chatKey] ?: 0L
            val readSeq = readSeqByChat[chatKey] ?: 0L
            val markedReadAfterFetchStart = readSeq > startMessageSeq
            val minUnreadSeq = if (markedReadAfterFetchStart) readSeq else startMessageSeq
            val postFetchUnreads = unreadEventsByChat[chatKey].orEmpty().filter { ev ->
                ev.seq > minUnreadSeq && isStrictlyNewer(ev.atIso, inc.lastAt)
            }
            if (postFetchUnreads.isEmpty()) {
                unreadEventsByChat.remove(chatKey)
            } else {
                unreadEventsByChat[chatKey] = postFetchUnreads
            }
            val baseUnread = if (markedReadAfterFetchStart) 0 else inc.unread
            val mergedUnread = baseUnread + postFetchUnreads.size

            if (prev != null && chatSeq > startMessageSeq && isStrictlyNewer(prev.lastAt, inc.lastAt)) {
                // One asked since the request is not in its answer yet.
                val asked = inc.asked ?: prev.asked?.takeIf { isStrictlyNewer(it.at, inc.lastAt) }
                result += prev.copy(
                    unread = mergedUnread,
                    questions = if (inc.asked == null && asked != null) 1 else inc.questions,
                    asked = asked,
                )
            } else {
                result += inc.copy(unread = mergedUnread)
            }
        }
        // Preserve brand-new chats that arrived via SSE after GET started (using local counter, no clock).
        for (prev in existing) {
            if (prev.peer !in seen) {
                val chatKey = "agent:${prev.peer}"
                if ((lastMessageSeqByChat[chatKey] ?: 0L) > startMessageSeq) {
                    result += prev
                } else {
                    unreadEventsByChat.remove(chatKey)
                }
            }
        }
        return result
    }

    private fun mergeGroupSummaries(
        existing: List<GroupConversationSummary>,
        incoming: List<GroupConversationSummary>,
        lastMessageSeqByChat: Map<String, Long>,
        readSeqByChat: Map<String, Long>,
        unreadEventsByChat: MutableMap<String, List<LocalUnreadEvent>>,
        startMessageSeq: Long,
    ): List<GroupConversationSummary> {
        val existingById = existing.associateBy { it.groupId }
        val result = mutableListOf<GroupConversationSummary>()
        val seen = HashSet<String>(incoming.size)

        for (inc in incoming) {
            seen.add(inc.groupId)
            val chatKey = "group:${inc.groupId}"
            val prev = existingById[inc.groupId]
            val chatSeq = lastMessageSeqByChat[chatKey] ?: 0L
            val readSeq = readSeqByChat[chatKey] ?: 0L
            val markedReadAfterFetchStart = readSeq > startMessageSeq
            val minUnreadSeq = if (markedReadAfterFetchStart) readSeq else startMessageSeq
            val postFetchUnreads = unreadEventsByChat[chatKey].orEmpty().filter { ev ->
                ev.seq > minUnreadSeq && isStrictlyNewer(ev.atIso, inc.lastAt)
            }
            if (postFetchUnreads.isEmpty()) {
                unreadEventsByChat.remove(chatKey)
            } else {
                unreadEventsByChat[chatKey] = postFetchUnreads
            }
            val baseUnread = if (markedReadAfterFetchStart) 0 else inc.unread
            val mergedUnread = baseUnread + postFetchUnreads.size

            if (prev != null && chatSeq > startMessageSeq && isStrictlyNewer(prev.lastAt, inc.lastAt)) {
                // One asked since the request is not in its answer yet.
                val asked = inc.asked ?: prev.asked?.takeIf { isStrictlyNewer(it.at, inc.lastAt) }
                result += prev.copy(
                    unread = mergedUnread,
                    questions = if (inc.asked == null && asked != null) 1 else inc.questions,
                    asked = asked,
                )
            } else {
                result += inc.copy(unread = mergedUnread)
            }
        }
        for (prev in existing) {
            if (prev.groupId !in seen) {
                val chatKey = "group:${prev.groupId}"
                if ((lastMessageSeqByChat[chatKey] ?: 0L) > startMessageSeq) {
                    result += prev
                } else {
                    unreadEventsByChat.remove(chatKey)
                }
            }
        }
        return result
    }

    internal fun isStrictlyNewer(candidateIso: String, baselineIso: String): Boolean {
        val cand = parseInstant(candidateIso) ?: return false
        val base = parseInstant(baselineIso) ?: return true
        return cand.isAfter(base)
    }

    internal fun parseInstant(iso: String?): Instant? {
        if (iso.isNullOrBlank()) return null
        return runCatching { Instant.parse(iso) }.getOrNull()
    }
}
