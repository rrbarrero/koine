package dev.koine.android.data.chats

import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.AgentConversationSummary
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.data.model.AskedQuestion
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.model.GroupConversationSummary
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.data.model.QuotaPause
import dev.koine.android.data.quota.QuotaLogic
import dev.koine.android.data.settings.OfflineVisibilityLogic
import java.time.Instant
import java.util.Locale

data class ChatListRow(
    val target: ChatTarget,
    val title: String,
    val subtitle: String,
    val badgeTag: String?,
    val isGroup: Boolean,
    val isOnline: Boolean,
    val unreadCount: Int,
    val lastAt: String,
    val lastAtMs: Long = 0L,
    val groupOnlineMembers: Int = 0,
    val groupTotalMembers: Int = 0,
    val groupDescription: String = "",
    val mentionsOnly: Boolean = false,
    val isFavorite: Boolean = false,
    val waitingApproval: ApprovalItem? = null,
    val quotaPause: QuotaPause? = null,
    val lastTextPreview: String? = null,
    val lastDirection: String? = null,
    val lastFromDisplayName: String? = null,
    val lastFilesCount: Int = 0,
    val asked: AskedQuestion? = null,
    val askedByDisplayName: String? = null,
) {
    val hasLastMessagePreview: Boolean
        get() = !lastTextPreview.isNullOrBlank() || lastFilesCount > 0
}

data class ChatListSections(
    val waiting: List<ChatListRow> = emptyList(),
    /** The chats whose question has waited longest, a handful; the others are only marked. */
    val asking: List<ChatListRow> = emptyList(),
    val favorites: List<ChatListRow> = emptyList(),
    val recent: List<ChatListRow> = emptyList(),
) {
    val isEmpty: Boolean
        get() = waiting.isEmpty() && asking.isEmpty() && favorites.isEmpty() && recent.isEmpty()
}

object ChatLogic {

    private const val PREVIEW_CHARS = 160
    private const val MAX_ASKING = 5
    private val MENTION_REGEX = Regex("""(?:^|[^\w@])@([\w-]+(?:\.[\w-]+)*)""")
    private val WHITESPACE_REGEX = Regex("""\s+""")
    private val FENCED_CODE_REGEX = Regex("""```[\w+-]*""")
    private val MARKDOWN_LINK_REGEX = Regex("""!?\[([^\]]*)\]\((?:[^)]*\)|[^)]*$)""")
    private val BOLD_PAIR_REGEX = Regex("""\*\*(\S[^*]*)\*\*""")
    private val BOLD_OPEN_REGEX = Regex("""(^|\s)\*\*(?=\w)""")
    private val LEADING_MD_REGEX = Regex("""^(?:#{1,6}|>|[-*+]) """)
    private val INLINE_HEADING_REGEX = Regex(""" #{1,6} """)

    /**
     * Exact port of `previewText(text)` from crates/koined/web/app.js.
     * Strips Markdown syntax and collapses to a single plain-text line (<= 160 chars).
     */
    fun previewText(text: String?): String {
        if (text.isNullOrBlank()) return ""
        val collapsed = text.take(2000).trim().replace(WHITESPACE_REGEX, " ")
        val cut = takeCodePoints(collapsed, PREVIEW_CHARS)
        return cut
            .replace(FENCED_CODE_REGEX, " ")
            .replace(MARKDOWN_LINK_REGEX, "$1")
            .replace(BOLD_PAIR_REGEX, "$1")
            .replace(BOLD_OPEN_REGEX, "$1")
            .replace("`", "")
            .replace(LEADING_MD_REGEX, "")
            .replace(INLINE_HEADING_REGEX, " ")
            .replace(WHITESPACE_REGEX, " ")
            .trim()
    }

    private fun takeCodePoints(input: String, maxCodePoints: Int): String {
        if (input.length <= maxCodePoints) return input
        var count = 0
        var offset = 0
        while (offset < input.length && count < maxCodePoints) {
            offset += Character.charCount(input.codePointAt(offset))
            count++
        }
        return input.substring(0, offset)
    }

    /**
     * Builds the WhatsApp-style recency-ordered chat list matching crates/koined/web/app.js:
     * 1. Waiting for approval (soonest expiry first)
     * 2. Waiting for an answer: the five asked first
     * 3. Favorites (agents + groups mixed, most recent first, ties by name)
     * 4. Recent (agents + groups mixed, most recent first, ties by name; unread & online do NOT alter order)
     *
     * Agents without messages are hidden unless waiting for approval, favorited, or searching.
     * Groups without messages stay at the end of Recent (or Favorites) ordered by name.
     */
    fun buildChatListSections(
        agentSummaries: List<AgentConversationSummary>,
        groupSummaries: List<GroupConversationSummary>,
        groups: List<GroupInfo>,
        cards: Map<String, AgentCard>,
        hostLabels: Map<String, String>,
        approvals: List<ApprovalItem> = emptyList(),
        favorites: Set<String> = emptySet(),
        query: String = "",
        showOfflineAgents: Boolean = true,
        /** Offline, but it can be woken: never hidden. */
        asleep: Set<String> = emptySet(),
        nowMs: Long = System.currentTimeMillis(),
    ): ChatListSections {
        val q = query.trim().lowercase(Locale.ROOT)
        val searching = q.isNotEmpty()
        fun matches(vararg values: String?): Boolean {
            if (!searching) return true
            return values.any { !it.isNullOrBlank() && it.lowercase(Locale.ROOT).contains(q) }
        }

        // First active (non-expired) approval per agent identity, ordered by soonest expiry.
        val pendingByAgent = LinkedHashMap<String, ApprovalItem>()
        approvals
            .filter { item ->
                val exp = parseIsoMillis(item.expiresAt)
                exp == null || exp > nowMs
            }
            .sortedBy { parseIsoMillis(it.expiresAt) ?: Long.MAX_VALUE }
            .forEach { item ->
                if (item.agent !in pendingByAgent) {
                    pendingByAgent[item.agent] = item
                }
            }

        val groupActivityById = groupSummaries.associateBy { it.groupId }
        val groupNamespaces = groups.map { it.namespace }.toSet()
        val multiNamespaceGroups = groupNamespaces.size > 1

        val groupRows = groups.mapNotNull { g ->
            val memberNames = g.members.map { id ->
                cards["${g.namespace}:$id"]?.displayName ?: id
            }
            if (!matches(g.displayName, g.name, g.description, *memberNames.toTypedArray())) {
                return@mapNotNull null
            }
            val summary = groupActivityById[g.id] ?: groupActivityById["${g.namespace}:${g.name}"]
            val onlineMembers = g.members.count { memberId ->
                cards["${g.namespace}:$memberId"]?.online == true
            }
            val title = if (multiNamespaceGroups) "${g.displayName} · ${g.namespace}" else g.displayName
            val lastAt = summary?.lastAt.orEmpty()
            val lastAtMs = parseIsoMillis(lastAt) ?: 0L
            val target = ChatTarget.Group(groupId = g.id, namespace = g.namespace, name = g.name)
            val cleanedText = previewText(summary?.lastText).takeIf { it.isNotBlank() }
            val lastFrom = summary?.lastFrom?.takeIf { it.isNotBlank() }
            val lastFromName = if (summary?.lastDirection != "sent" && lastFrom != null) {
                cards["${g.namespace}:$lastFrom"]?.displayName ?: lastFrom
            } else {
                null
            }
            ChatListRow(
                target = target,
                title = title,
                subtitle = g.description,
                badgeTag = null,
                isGroup = true,
                isOnline = onlineMembers > 0,
                unreadCount = summary?.unread ?: 0,
                lastAt = lastAt,
                lastAtMs = lastAtMs,
                groupOnlineMembers = onlineMembers,
                groupTotalMembers = g.members.size,
                groupDescription = g.description,
                mentionsOnly = g.mentionsChoose,
                isFavorite = target.key in favorites,
                lastTextPreview = cleanedText,
                lastDirection = summary?.lastDirection,
                lastFromDisplayName = lastFromName,
                lastFilesCount = summary?.lastFiles ?: 0,
                asked = summary?.asked,
                askedByDisplayName = summary?.asked?.from?.takeIf { it.isNotBlank() }?.let { from ->
                    val id = from.substringAfter(':', from)
                    cards["${g.namespace}:$id"]?.displayName ?: id
                },
            )
        }

        val summaryByPeer = agentSummaries.associateBy { it.peer }
        val allAgentIds = (summaryByPeer.keys + cards.keys + pendingByAgent.keys).distinct()
        val waitingRows = mutableListOf<ChatListRow>()
        val otherAgentRows = mutableListOf<ChatListRow>()

        for (identity in allAgentIds) {
            val card = cards[identity]
            if (card != null && !isChatCapableAgent(card.kind)) continue
            val summary = summaryByPeer[identity]
            val approval = pendingByAgent[identity]
            val target = ChatTarget.Agent(identity)
            val isFav = target.key in favorites
            val lastAt = summary?.lastAt.orEmpty()
            val lastAtMs = parseIsoMillis(lastAt) ?: 0L
            val hasConversation = lastAt.isNotBlank()

            if (!searching && !hasConversation && approval == null && !isFav) {
                continue
            }

            val agentId = identity.substringAfter(':', identity)
            val title = card?.displayName ?: agentId
            val machine = card?.host?.takeIf { it.isNotBlank() }?.let { hostLabels[it] ?: it }
            if (!matches(title, identity, agentId, machine, card?.kind, card?.cwd)) {
                continue
            }

            val isOnline = card?.online == true
            val unreadCount = summary?.unread ?: 0
            if (!OfflineVisibilityLogic.shouldShowChatRow(
                    isGroup = false,
                    online = isOnline,
                    unreadCount = unreadCount,
                    pendingApprovalsCount = if (approval != null || summary?.asked != null) 1 else 0,
                    isFavorite = isFav,
                    showOfflineAgents = showOfflineAgents || identity in asleep,
                    hasSearchQuery = searching,
                )
            ) {
                continue
            }

            val cleanedText = previewText(summary?.lastText).takeIf { it.isNotBlank() }
            val row = ChatListRow(
                target = target,
                title = title,
                subtitle = machine ?: identity.substringBefore(':', "default"),
                badgeTag = card?.kind,
                isGroup = false,
                isOnline = isOnline,
                unreadCount = unreadCount,
                lastAt = lastAt,
                lastAtMs = lastAtMs,
                isFavorite = isFav,
                waitingApproval = approval,
                quotaPause = QuotaLogic.activeQuotaPause(card),
                lastTextPreview = cleanedText,
                lastDirection = summary?.lastDirection,
                lastFromDisplayName = null,
                lastFilesCount = summary?.lastFiles ?: 0,
                asked = summary?.asked,
            )

            if (approval != null) {
                waitingRows += row
            } else {
                otherAgentRows += row
            }
        }

        val sortedWaiting = waitingRows.sortedWith(
            compareBy<ChatListRow> { parseIsoMillis(it.waitingApproval?.expiresAt) ?: Long.MAX_VALUE }
                .thenBy { it.title.lowercase(Locale.ROOT) },
        )

        val combined = (groupRows + otherAgentRows).sortedWith(
            compareByDescending<ChatListRow> { it.lastAtMs }
                .thenBy { it.title.lowercase(Locale.ROOT) },
        )

        // One that also waits for an approval has both rows: each opens its own thing.
        val asking = (combined + waitingRows).filter { it.asked != null }
            .sortedWith(
                compareBy<ChatListRow> { parseIsoMillis(it.asked?.at) ?: Long.MAX_VALUE }
                    .thenBy { it.title.lowercase(Locale.ROOT) },
            )
            .take(MAX_ASKING)
        val placed = asking.mapTo(HashSet()) { it.target.key }
        val favoriteRows = combined.filter { it.isFavorite && it.target.key !in placed }
        val recentRows = combined.filter { !it.isFavorite && it.target.key !in placed }

        return ChatListSections(
            waiting = sortedWaiting,
            asking = asking.map { it.copy(waitingApproval = null) },
            favorites = favoriteRows,
            recent = recentRows,
        )
    }

    private fun parseIsoMillis(iso: String?): Long? {
        if (iso.isNullOrBlank()) return null
        return runCatching { Instant.parse(iso).toEpochMilli() }.getOrNull()
    }

    /**
     * Extracts normalized (lowercase) `@mention` tokens from [text].
     * Ignores `@` preceded by a word character (such as email addresses).
     */
    fun extractMentions(text: String): Set<String> {
        return MENTION_REGEX.findAll(text)
            .map { it.groupValues[1].lowercase() }
            .toSet()
    }

    /**
     * Exact port of `mentionedMembers(g, text)` from crates/koined/web/app.js.
     * Matches `@alias` or `@id` (case-insensitive) against group members.
     */
    fun mentionedMembers(
        group: GroupInfo,
        cards: Map<String, AgentCard>,
        text: String,
    ): List<String> {
        if (!group.mentionsChoose) return emptyList()
        val named = extractMentions(text)
        if (named.isEmpty()) return emptyList()

        return group.members.filter { memberId ->
            val identity = "${group.namespace}:$memberId"
            val displayName = cards[identity]?.displayName ?: memberId
            memberId.lowercase() in named || displayName.lowercase() in named
        }
    }

    /**
     * Returns any `@mention` tokens in [text] that do not match any member's `id` or
     * resolved `displayName` in [group]. Empty when [group.mentionsChoose] is false.
     */
    fun unresolvedMentions(
        group: GroupInfo,
        cards: Map<String, AgentCard>,
        text: String,
    ): Set<String> {
        if (!group.mentionsChoose) return emptySet()
        val named = extractMentions(text)
        if (named.isEmpty()) return emptySet()

        val knownNames = buildSet {
            for (memberId in group.members) {
                add(memberId.lowercase())
                val identity = "${group.namespace}:$memberId"
                cards[identity]?.displayName?.lowercase()?.let(::add)
            }
        }
        return named - knownNames
    }

    /**
     * Group messages (non-blank `group`) belong ONLY to the group's chat,
     * never to the individual agent's 1:1 chat.
     */
    fun belongsToAgentChat(message: ChatMessage, agentIdentity: String): Boolean {
        if (!message.group.isNullOrBlank()) return false
        return message.peer == agentIdentity
    }

    fun belongsToGroupChat(message: ChatMessage, group: GroupInfo): Boolean {
        val (ns, name) = ChatSyncLogic.resolveGroupIdentity(message) ?: return false
        return ns == group.namespace && name == group.name
    }

    /**
     * `fyi: true` is an informational copy: displayed in the thread,
     * but never counted as unread.
     */
    fun countsAsUnread(message: ChatMessage): Boolean {
        return !message.isSent && !message.fyi
    }

    /**
     * Deduplicates incoming messages by `id`.
     * For sent group messages, multiple per-peer copies share the same `id`
     * (from `message_id`), so their `peers` lists are merged cleanly.
     */
    fun mergeMessage(
        existing: List<ChatMessage>,
        incoming: ChatMessage,
        isGroup: Boolean,
    ): List<ChatMessage> {
        val index = existing.indexOfFirst { it.id == incoming.id && it.direction == incoming.direction }
        if (index < 0) {
            return existing + incoming
        }
        val current = existing[index]
        val mergedPeers = if (isGroup) {
            val fromCurrent = current.peers.ifEmpty {
                listOfNotNull(current.peer.substringAfter(':', "").takeIf { it.isNotBlank() })
            }
            val fromIncoming = incoming.peers.ifEmpty {
                listOfNotNull(incoming.peer.substringAfter(':', "").takeIf { it.isNotBlank() })
            }
            (fromCurrent + fromIncoming).distinct()
        } else {
            current.peers
        }
        val updated = current.copy(
            peers = mergedPeers,
            attachments = current.attachments.ifEmpty { incoming.attachments },
        )
        return existing.toMutableList().apply { set(index, updated) }
    }

    /**
     * Operators and launchers are never shown as chat-capable agents.
     */
    fun isChatCapableAgent(kind: String): Boolean {
        val normalized = kind.lowercase()
        return normalized != "operator" && normalized != "launcher"
    }
}
