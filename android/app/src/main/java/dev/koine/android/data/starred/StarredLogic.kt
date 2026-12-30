package dev.koine.android.data.starred

import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.model.StarChangeEvent

/**
 * Pure helpers for starred messages matching `crates/koined/web/app.js`.
 */
object StarredLogic {

    /**
     * Canonical key for a message within its chat.
     * Sent group messages share `(direction = "sent", id)` across per-peer copies.
     */
    fun messageKey(message: ChatMessage): String {
        val peerPart = if (message.direction == "sent") "" else message.peer
        return "${message.direction}:${message.id}:$peerPart"
    }

    fun messageKey(peer: String, direction: String, id: String): String {
        val peerPart = if (direction == "sent") "" else peer
        return "$direction:$id:$peerPart"
    }

    /**
     * Resolves the [ChatTarget] a message belongs to.
     */
    fun messageChatTarget(message: ChatMessage): ChatTarget {
        val groupName = message.group?.trim()?.takeIf { it.isNotEmpty() }
        if (groupName != null) {
            val namespace = message.peer.substringBefore(':', "default").ifBlank { "default" }
            return ChatTarget.Group(
                groupId = "$namespace:$groupName",
                namespace = namespace,
                name = groupName,
            )
        }
        return ChatTarget.Agent(message.peer)
    }

    fun changeChatTarget(change: StarChangeEvent): ChatTarget? {
        val peer = change.peer?.takeIf { it.isNotBlank() } ?: return null
        val groupName = change.group?.trim()?.takeIf { it.isNotEmpty() }
        if (groupName != null) {
            val namespace = peer.substringBefore(':', "default").ifBlank { "default" }
            return ChatTarget.Group(
                groupId = "$namespace:$groupName",
                namespace = namespace,
                name = groupName,
            )
        }
        return ChatTarget.Agent(peer)
    }

    /**
     * Applies a single live `starred` SSE event to the currently open chat's messages.
     */
    fun applyStarChange(
        messages: List<ChatMessage>,
        openTarget: ChatTarget,
        change: StarChangeEvent,
    ): List<ChatMessage> {
        if (change.reload) return messages
        val peer = change.peer ?: return messages
        val direction = change.direction ?: return messages
        val id = change.id ?: return messages
        val changeTarget = changeChatTarget(change) ?: return messages
        if (changeTarget.key != openTarget.key) return messages

        val targetKey = messageKey(peer, direction, id)
        return messages.map { msg ->
            if (messageKey(msg) == targetKey) {
                msg.copy(starredAt = change.starredAt)
            } else {
                msg
            }
        }
    }

    /**
     * Reconciles all stars in [messages] against a fresh `/api/v1/admin/starred` response
     * for that chat (used after `{"reload": true}`).
     */
    fun syncStars(
        messages: List<ChatMessage>,
        starredForChat: List<ChatMessage>,
    ): List<ChatMessage> {
        val byKey = starredForChat.associate { messageKey(it) to it.starredAt }
        return messages.map { msg ->
            val updated = byKey[messageKey(msg)]
            if (msg.starredAt != updated) msg.copy(starredAt = updated) else msg
        }
    }

    /**
     * Filters a full starred list to [filterChat], or returns all when null.
     */
    fun filterByChat(
        messages: List<ChatMessage>,
        filterChat: ChatTarget?,
    ): List<ChatMessage> {
        if (filterChat == null) return messages
        return messages.filter { messageChatTarget(it).key == filterChat.key }
    }

    /**
     * Merges a `/context` window into an existing history-view list when loading
     * older (`before = true`) or newer (`before = false`) messages around [anchorKey].
     */
    fun mergeContextWindow(
        current: List<ChatMessage>,
        contextMessages: List<ChatMessage>,
        anchorKey: String,
        before: Boolean,
    ): List<ChatMessage> {
        val have = current.mapTo(mutableSetOf()) { messageKey(it) }
        val anchorIdx = contextMessages.indexOfFirst { messageKey(it) == anchorKey }
        val additions = if (anchorIdx >= 0) {
            if (before) {
                contextMessages.subList(0, anchorIdx)
            } else {
                contextMessages.subList(anchorIdx + 1, contextMessages.size)
            }
        } else {
            contextMessages
        }.filter { messageKey(it) !in have }

        return if (before) additions + current else current + additions
    }

    /**
     * Returns whether the star-limit warning (90% of limit) should be shown.
     */
    fun shouldShowLimitWarning(totalCount: Int, limit: Int): Boolean {
        return limit > 0 && totalCount * 10 >= limit * 9
    }
}
