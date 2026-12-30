package dev.koine.android.data.settings

/**
 * Pure visibility rules for the "Show offline agents" setting across Chats, Agents, and Quotas.
 */
object OfflineVisibilityLogic {

    /**
     * Whether an agent entry should appear in Agents or Quotas.
     * - When [showOfflineAgents] is true, all agents are shown.
     * - When [hasSearchQuery] is true, search also finds offline agents.
     * - Otherwise only online agents or agents with a pending approval are shown.
     */
    fun shouldShowAgent(
        online: Boolean,
        pendingApprovalsCount: Int,
        showOfflineAgents: Boolean,
        hasSearchQuery: Boolean,
        hasWaitingAlert: Boolean = false,
    ): Boolean {
        if (showOfflineAgents || hasSearchQuery) return true
        return online || pendingApprovalsCount > 0 || hasWaitingAlert
    }

    /**
     * Whether a row should appear in Chats.
     * - Groups are always shown, even if every member is offline.
     * - When [showOfflineAgents] or [hasSearchQuery] is true, all rows are shown.
     * - Otherwise offline agents are hidden unless they have unread messages,
     *   a pending approval, or are marked as favorite.
     */
    fun shouldShowChatRow(
        isGroup: Boolean,
        online: Boolean,
        unreadCount: Int,
        pendingApprovalsCount: Int,
        isFavorite: Boolean,
        showOfflineAgents: Boolean,
        hasSearchQuery: Boolean,
    ): Boolean {
        if (isGroup || showOfflineAgents || hasSearchQuery) return true
        return online || unreadCount > 0 || pendingApprovalsCount > 0 || isFavorite
    }

    /**
     * Whether an empty list is caused specifically by all items being offline while
     * [showOfflineAgents] is disabled (so the UI explains it and offers opening Settings).
     */
    fun isEmptyBecauseAllOffline(
        totalCount: Int,
        visibleCount: Int,
        showOfflineAgents: Boolean,
        hasSearchQuery: Boolean,
    ): Boolean {
        return !showOfflineAgents && !hasSearchQuery && totalCount > 0 && visibleCount == 0
    }
}
