package dev.koine.android.data.chats

import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.GroupInfo

object ChatLogic {

    private val MENTION_REGEX = Regex("""(?:^|[^\w@])@([\w-]+(?:\.[\w-]+)*)""")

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
        val named = MENTION_REGEX.findAll(text)
            .map { it.groupValues[1].lowercase() }
            .toSet()
        if (named.isEmpty()) return emptyList()

        return group.members.filter { memberId ->
            val identity = "${group.namespace}:$memberId"
            val displayName = cards[identity]?.displayName ?: memberId
            memberId.lowercase() in named || displayName.lowercase() in named
        }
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
        val msgGroup = message.group?.takeIf { it.isNotBlank() } ?: return false
        return msgGroup == group.name || msgGroup == group.id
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
