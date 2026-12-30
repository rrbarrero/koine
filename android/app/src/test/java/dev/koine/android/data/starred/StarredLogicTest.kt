package dev.koine.android.data.starred

import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.model.StarChangeEvent
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class StarredLogicTest {

    @Test
    fun messageKeyDeduplicatesSentGroupCopiesAcrossPeers() {
        val sentA = ChatMessage(id = "g1", peer = "default:alpha", direction = "sent", group = "dev")
        val sentB = ChatMessage(id = "g1", peer = "default:beta", direction = "sent", group = "dev")
        assertEquals(StarredLogic.messageKey(sentA), StarredLogic.messageKey(sentB))

        val recvA = ChatMessage(id = "r1", peer = "default:alpha", direction = "received", group = "dev")
        val recvB = ChatMessage(id = "r1", peer = "default:beta", direction = "received", group = "dev")
        assertFalse(StarredLogic.messageKey(recvA) == StarredLogic.messageKey(recvB))
    }

    @Test
    fun messageChatTargetResolvesAgentAndGroup() {
        val agentMsg = ChatMessage(id = "m1", peer = "default:reef", direction = "received")
        assertEquals(ChatTarget.Agent("default:reef"), StarredLogic.messageChatTarget(agentMsg))

        val groupMsg = ChatMessage(id = "g1", peer = "team:prism", direction = "sent", group = "payments")
        assertEquals(
            ChatTarget.Group("team:payments", "team", "payments"),
            StarredLogic.messageChatTarget(groupMsg),
        )
    }

    @Test
    fun applyStarChangeUpdatesMatchingOpenChatOnly() {
        val openTarget = ChatTarget.Agent("default:reef")
        val m1 = ChatMessage(id = "r1", peer = "default:reef", direction = "received", text = "hi")
        val m2 = ChatMessage(id = "r2", peer = "default:reef", direction = "received", text = "there")

        // Star from panel on open chat
        val starred = StarredLogic.applyStarChange(
            messages = listOf(m1, m2),
            openTarget = openTarget,
            change = StarChangeEvent(
                peer = "default:reef",
                direction = "received",
                id = "r1",
                starredAt = "2026-12-30T10:00:00Z",
            ),
        )
        assertEquals("2026-12-30T10:00:00Z", starred[0].starredAt)
        assertNull(starred[1].starredAt)

        // Unstar from panel on open chat
        val unstarred = StarredLogic.applyStarChange(
            messages = starred,
            openTarget = openTarget,
            change = StarChangeEvent(
                peer = "default:reef",
                direction = "received",
                id = "r1",
                starredAt = null,
            ),
        )
        assertNull(unstarred[0].starredAt)

        // Star change for a different chat does not touch open chat
        val untouched = StarredLogic.applyStarChange(
            messages = starred,
            openTarget = openTarget,
            change = StarChangeEvent(
                peer = "default:other",
                direction = "received",
                id = "r1",
                starredAt = null,
            ),
        )
        assertEquals("2026-12-30T10:00:00Z", untouched[0].starredAt)
    }

    @Test
    fun syncStarsReconcilesAddedAndRemovedStars() {
        val m1 = ChatMessage(id = "1", peer = "default:reef", direction = "received", starredAt = "old")
        val m2 = ChatMessage(id = "2", peer = "default:reef", direction = "received", starredAt = null)
        val serverStarred = listOf(
            ChatMessage(id = "2", peer = "default:reef", direction = "received", starredAt = "2026-12-30T10:05:00Z"),
        )
        val synced = StarredLogic.syncStars(listOf(m1, m2), serverStarred)
        assertNull(synced[0].starredAt)
        assertEquals("2026-12-30T10:05:00Z", synced[1].starredAt)
    }

    @Test
    fun mergeContextWindowPrependsOlderAndAppendsNewerWithoutDuplicates() {
        val m2 = ChatMessage(id = "2", peer = "default:reef", direction = "received")
        val m3 = ChatMessage(id = "3", peer = "default:reef", direction = "received")
        val m1 = ChatMessage(id = "1", peer = "default:reef", direction = "received")
        val m4 = ChatMessage(id = "4", peer = "default:reef", direction = "received")

        val withOlder = StarredLogic.mergeContextWindow(
            current = listOf(m2, m3),
            contextMessages = listOf(m1, m2, m3),
            anchorKey = StarredLogic.messageKey(m2),
            before = true,
        )
        assertEquals(listOf("1", "2", "3"), withOlder.map { it.id })

        val withNewer = StarredLogic.mergeContextWindow(
            current = withOlder,
            contextMessages = listOf(m2, m3, m4),
            anchorKey = StarredLogic.messageKey(m3),
            before = false,
        )
        assertEquals(listOf("1", "2", "3", "4"), withNewer.map { it.id })
    }

    @Test
    fun limitWarningTriggersAtNinetyPercent() {
        assertFalse(StarredLogic.shouldShowLimitWarning(449, 500))
        assertTrue(StarredLogic.shouldShowLimitWarning(450, 500))
        assertTrue(StarredLogic.shouldShowLimitWarning(500, 500))
    }
}
