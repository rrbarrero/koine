package dev.koine.android.data.settings

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class OfflineVisibilityLogicTest {

    @Test
    fun offlineAgentIsHiddenInAgentsAndQuotasUnlessApprovalSearchOrSettingOn() {
        assertFalse(
            OfflineVisibilityLogic.shouldShowAgent(
                online = false,
                pendingApprovalsCount = 0,
                showOfflineAgents = false,
                hasSearchQuery = false,
            ),
        )
        assertTrue(
            OfflineVisibilityLogic.shouldShowAgent(
                online = true,
                pendingApprovalsCount = 0,
                showOfflineAgents = false,
                hasSearchQuery = false,
            ),
        )
        assertTrue(
            OfflineVisibilityLogic.shouldShowAgent(
                online = false,
                pendingApprovalsCount = 1,
                showOfflineAgents = false,
                hasSearchQuery = false,
            ),
        )
        assertTrue(
            OfflineVisibilityLogic.shouldShowAgent(
                online = false,
                pendingApprovalsCount = 0,
                showOfflineAgents = false,
                hasSearchQuery = true,
            ),
        )
        assertTrue(
            OfflineVisibilityLogic.shouldShowAgent(
                online = false,
                pendingApprovalsCount = 0,
                showOfflineAgents = true,
                hasSearchQuery = false,
            ),
        )
    }

    @Test
    fun chatsVisibilityRespectsUnreadApprovalFavoriteGroupSearchAndReadTransition() {
        // Offline plain agent hidden when setting off
        assertFalse(
            OfflineVisibilityLogic.shouldShowChatRow(
                isGroup = false,
                online = false,
                unreadCount = 0,
                pendingApprovalsCount = 0,
                isFavorite = false,
                showOfflineAgents = false,
                hasSearchQuery = false,
            ),
        )
        // Group always visible even when all members offline
        assertTrue(
            OfflineVisibilityLogic.shouldShowChatRow(
                isGroup = true,
                online = false,
                unreadCount = 0,
                pendingApprovalsCount = 0,
                isFavorite = false,
                showOfflineAgents = false,
                hasSearchQuery = false,
            ),
        )
        // Offline agent with unread message is visible
        assertTrue(
            OfflineVisibilityLogic.shouldShowChatRow(
                isGroup = false,
                online = false,
                unreadCount = 1,
                pendingApprovalsCount = 0,
                isFavorite = false,
                showOfflineAgents = false,
                hasSearchQuery = false,
            ),
        )
        // Transition from unread -> read hides the offline agent again
        assertFalse(
            OfflineVisibilityLogic.shouldShowChatRow(
                isGroup = false,
                online = false,
                unreadCount = 0,
                pendingApprovalsCount = 0,
                isFavorite = false,
                showOfflineAgents = false,
                hasSearchQuery = false,
            ),
        )
        // Offline agent with pending approval is visible
        assertTrue(
            OfflineVisibilityLogic.shouldShowChatRow(
                isGroup = false,
                online = false,
                unreadCount = 0,
                pendingApprovalsCount = 1,
                isFavorite = false,
                showOfflineAgents = false,
                hasSearchQuery = false,
            ),
        )
        // Offline favorite agent is visible
        assertTrue(
            OfflineVisibilityLogic.shouldShowChatRow(
                isGroup = false,
                online = false,
                unreadCount = 0,
                pendingApprovalsCount = 0,
                isFavorite = true,
                showOfflineAgents = false,
                hasSearchQuery = false,
            ),
        )
        // Search finds offline agents in Chats
        assertTrue(
            OfflineVisibilityLogic.shouldShowChatRow(
                isGroup = false,
                online = false,
                unreadCount = 0,
                pendingApprovalsCount = 0,
                isFavorite = false,
                showOfflineAgents = false,
                hasSearchQuery = true,
            ),
        )
    }

    @Test
    fun emptyBecauseAllOfflineOnlyTriggersWhenHiddenBySetting() {
        assertTrue(
            OfflineVisibilityLogic.isEmptyBecauseAllOffline(
                totalCount = 3,
                visibleCount = 0,
                showOfflineAgents = false,
                hasSearchQuery = false,
            ),
        )
        assertFalse(
            OfflineVisibilityLogic.isEmptyBecauseAllOffline(
                totalCount = 0,
                visibleCount = 0,
                showOfflineAgents = false,
                hasSearchQuery = false,
            ),
        )
        assertFalse(
            OfflineVisibilityLogic.isEmptyBecauseAllOffline(
                totalCount = 3,
                visibleCount = 0,
                showOfflineAgents = false,
                hasSearchQuery = true,
            ),
        )
        assertFalse(
            OfflineVisibilityLogic.isEmptyBecauseAllOffline(
                totalCount = 3,
                visibleCount = 0,
                showOfflineAgents = true,
                hasSearchQuery = false,
            ),
        )
    }
}
