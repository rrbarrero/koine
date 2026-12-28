package dev.koine.android.data.chats

import dev.koine.android.data.model.AgentConversationSummary
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.ConversationsActivityResponse
import dev.koine.android.data.model.FavoriteItem
import dev.koine.android.data.model.GroupConversationSummary
import dev.koine.android.data.model.GroupInfo
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ChatSyncLogicTest {

    @Test
    fun `bug1 stale GET conversations does not overwrite newer confirmed favorite or SSE favorites`() {
        var state = ChatSyncState(
            favoritesSupported = true,
            serverFavorites = emptySet(),
        )
        val (s1, getToken) = ChatSyncLogic.beginConversationsFetch(state)
        state = s1

        val (s2, nextOn) = ChatSyncLogic.beginFavoriteToggle(state, "agent:default:a1")
        assertTrue(nextOn)
        state = ChatSyncLogic.completeFavoriteToggleSuccess(
            state = s2,
            sessionGeneration = s2.sessionGeneration,
            key = "agent:default:a1",
            appliedOn = true,
        )
        assertEquals(setOf("agent:default:a1"), state.visibleFavorites)

        state = ChatSyncLogic.applyConversationsResponse(
            state = state,
            token = getToken,
            response = ConversationsActivityResponse(favorites = emptyList()),
        )
        assertEquals(setOf("agent:default:a1"), state.visibleFavorites)

        val (s3, getToken2) = ChatSyncLogic.beginConversationsFetch(state)
        state = ChatSyncLogic.applySseFavorites(
            s3,
            listOf(FavoriteItem("group", "default:ops")),
        )
        state = ChatSyncLogic.applyConversationsResponse(
            state = state,
            token = getToken2,
            response = ConversationsActivityResponse(
                favorites = listOf(FavoriteItem("agent", "default:a1")),
            ),
        )
        assertEquals(setOf("group:default:ops"), state.visibleFavorites)
    }

    @Test
    fun `bug1_clockSkew brand new agent and group SSE chats during GET survive even when server clock is behind phone`() {
        var state = ChatSyncState()
        val (s1, getToken) = ChatSyncLogic.beginConversationsFetch(state)
        state = s1

        // Server clock is 5 minutes behind the phone (e.g. 2020 timestamp), and neither chat is in the GET response!
        state = ChatSyncLogic.recordAgentMessage(
            state = state,
            peer = "default:brand-new-agent",
            at = "2020-01-01T00:00:01Z",
            text = "Hello new agent",
            direction = "received",
            from = "brand-new-agent",
            filesCount = 0,
            incrementUnread = true,
        )
        state = ChatSyncLogic.recordGroupMessage(
            state = state,
            namespace = "default",
            name = "brand-new-group",
            at = "2020-01-01T00:00:02Z",
            text = "Hello new group",
            direction = "received",
            from = "a1",
            filesCount = 0,
            incrementUnread = true,
        )

        // GET /conversations returns an empty list (captured right before those SSE messages)
        state = ChatSyncLogic.applyConversationsResponse(
            state = state,
            token = getToken,
            response = ConversationsActivityResponse(agents = emptyList(), groups = emptyList()),
        )

        assertEquals(listOf("default:brand-new-agent"), state.agentSummaries.map { it.peer })
        assertEquals(listOf("default:brand-new-group"), state.groupSummaries.map { it.groupId })
    }

    @Test
    fun `bug2 unread uses GET count plus post-fetch SSE unreads without double counting`() {
        // User had 5 unread locally in agent a1
        var state = ChatSyncState(
            agentSummaries = listOf(
                AgentConversationSummary(
                    peer = "default:a1",
                    lastAt = "2026-12-28T10:00:00Z",
                    unread = 5,
                    lastText = "Old msg",
                ),
            ),
        )

        // User reads all 5 in the web panel; app starts GET /conversations
        val (s1, getToken) = ChatSyncLogic.beginConversationsFetch(state)
        state = s1

        // While GET is in flight, 1 brand-new unread arrives via SSE at 10:05:00Z
        state = ChatSyncLogic.recordAgentMessage(
            state = state,
            peer = "default:a1",
            at = "2026-12-28T10:05:00Z",
            text = "New after panel read",
            direction = "received",
            from = "a1",
            filesCount = 0,
            incrementUnread = true,
        )
        // Before GET finishes, local count was 5 + 1 = 6
        assertEquals(6, state.agentSummaries.first { it.peer == "default:a1" }.unread)

        // GET returns 0 unread (panel read the 5) and lastAt = 10:00:00Z (before the 10:05:00Z SSE msg)
        state = ChatSyncLogic.applyConversationsResponse(
            state = state,
            token = getToken,
            response = ConversationsActivityResponse(
                agents = listOf(
                    AgentConversationSummary(
                        peer = "default:a1",
                        lastAt = "2026-12-28T10:00:00Z",
                        unread = 0,
                        lastText = "Old msg",
                    ),
                ),
            ),
        )
        // Must be 0 + 1 = 1, NOT maxOf(6, 0) = 6!
        val afterFirstGet = state.agentSummaries.first { it.peer == "default:a1" }
        assertEquals(1, afterFirstGet.unread)
        assertEquals("New after panel read", afterFirstGet.lastText)

        // Now test no double-counting when GET ALREADY includes the SSE message (lastAt == 10:06:00Z)
        val (s2, getToken2) = ChatSyncLogic.beginConversationsFetch(state)
        state = ChatSyncLogic.recordAgentMessage(
            state = s2,
            peer = "default:a1",
            at = "2026-12-28T10:06:00Z",
            text = "Included in GET 2",
            direction = "received",
            from = "a1",
            filesCount = 0,
            incrementUnread = true,
        )
        state = ChatSyncLogic.applyConversationsResponse(
            state = state,
            token = getToken2,
            response = ConversationsActivityResponse(
                agents = listOf(
                    AgentConversationSummary(
                        peer = "default:a1",
                        lastAt = "2026-12-28T10:06:00Z",
                        unread = 2, // GET already includes both the 10:05 and 10:06 messages!
                        lastText = "Included in GET 2",
                    ),
                ),
            ),
        )
        // Must be 2 (NOT 3!)
        assertEquals(2, state.agentSummaries.first { it.peer == "default:a1" }.unread)
    }

    @Test
    fun `bug2_outOfOrder GET is discarded and SSE newer summary survives GET in flight`() {
        var state = ChatSyncState()

        val (s1, tok1) = ChatSyncLogic.beginConversationsFetch(state)
        val (s2, tok2) = ChatSyncLogic.beginConversationsFetch(s1)
        state = s2

        state = ChatSyncLogic.recordAgentMessage(
            state = state,
            peer = "default:a1",
            at = "2026-12-28T10:00:05Z",
            text = "Fresh from SSE",
            direction = "received",
            from = "a1",
            filesCount = 0,
            incrementUnread = true,
        )

        state = ChatSyncLogic.applyConversationsResponse(
            state = state,
            token = tok2,
            response = ConversationsActivityResponse(
                agents = listOf(
                    AgentConversationSummary(
                        peer = "default:a1",
                        lastAt = "2026-12-28T10:00:01Z",
                        unread = 0,
                        lastText = "Older GET snapshot",
                    ),
                    AgentConversationSummary(
                        peer = "default:a2",
                        lastAt = "2026-12-28T09:50:00Z",
                        lastText = "From GET 2",
                    ),
                ),
            ),
        )
        val a1AfterGet2 = state.agentSummaries.first { it.peer == "default:a1" }
        assertEquals("Fresh from SSE", a1AfterGet2.lastText)
        assertEquals("2026-12-28T10:00:05Z", a1AfterGet2.lastAt)
        assertEquals(1, a1AfterGet2.unread)

        state = ChatSyncLogic.applyConversationsResponse(
            state = state,
            token = tok1,
            response = ConversationsActivityResponse(
                agents = listOf(
                    AgentConversationSummary(
                        peer = "default:a2",
                        lastAt = "2026-12-28T08:00:00Z",
                        lastText = "Stale GET 1",
                    ),
                ),
            ),
        )
        assertEquals(2, state.agentSummaries.size)
        assertEquals("From GET 2", state.agentSummaries.first { it.peer == "default:a2" }.lastText)
    }

    @Test
    fun `bug3 groups with same name in different namespaces never collide`() {
        val alphaOps = GroupInfo(id = "alpha:ops", namespace = "alpha", name = "ops")
        val betaOps = GroupInfo(id = "beta:ops", namespace = "beta", name = "ops")

        val msg = ChatMessage(
            id = "m1",
            peer = "beta:agent-1",
            direction = "received",
            from = "beta:agent-1",
            text = "Hello beta",
            at = "2026-12-28T10:10:00Z",
            group = "ops",
        )

        assertFalse(ChatLogic.belongsToGroupChat(msg, alphaOps))
        assertTrue(ChatLogic.belongsToGroupChat(msg, betaOps))
        assertEquals("beta" to "ops", ChatSyncLogic.resolveGroupIdentity(msg))

        val initial = listOf(
            GroupConversationSummary(namespace = "alpha", name = "ops", lastAt = "2026-12-28T09:00:00Z", lastText = "Alpha msg"),
        )
        val updated = ChatSyncLogic.upsertGroupSummary(
            current = initial,
            namespace = "beta",
            name = "ops",
            at = msg.at,
            text = msg.text,
            direction = "received",
            from = "agent-1",
            filesCount = 0,
            incrementUnread = true,
        )
        assertEquals(2, updated.size)
        assertEquals("Alpha msg", updated.first { it.groupId == "alpha:ops" }.lastText)
        assertEquals("Hello beta", updated.first { it.groupId == "beta:ops" }.lastText)
    }

    @Test
    fun `bug4 older message does not overwrite newer lastAt or lastText but still counts unread`() {
        var summaries = ChatSyncLogic.upsertAgentSummary(
            current = emptyList(),
            peer = "default:a1",
            at = "2026-12-28T10:00:05.500Z",
            text = "Agent reply",
            direction = "received",
            from = "a1",
            filesCount = 0,
            incrementUnread = true,
        )

        summaries = ChatSyncLogic.upsertAgentSummary(
            current = summaries,
            peer = "default:a1",
            at = "2026-12-28T10:00:01Z",
            text = "My earlier question",
            direction = "sent",
            from = "operator",
            filesCount = 0,
            incrementUnread = false,
        )
        assertEquals("Agent reply", summaries[0].lastText)
        assertEquals("2026-12-28T10:00:05.500Z", summaries[0].lastAt)
        assertEquals(1, summaries[0].unread)

        summaries = ChatSyncLogic.upsertAgentSummary(
            current = summaries,
            peer = "default:a1",
            at = "2026-12-28T10:00:02Z",
            text = "Delayed older message",
            direction = "received",
            from = "a1",
            filesCount = 0,
            incrementUnread = true,
        )
        assertEquals("Agent reply", summaries[0].lastText)
        assertEquals(2, summaries[0].unread)
    }

    @Test
    fun `bug5 failed toggle clears only pending intent and preserves authoritative serverFavorites`() {
        var state = ChatSyncState(
            favoritesSupported = true,
            serverFavorites = emptySet(),
        )
        val (s1, nextOn) = ChatSyncLogic.beginFavoriteToggle(state, "agent:default:a1")
        assertTrue(nextOn)
        assertEquals(setOf("agent:default:a1"), s1.visibleFavorites)

        val s2 = ChatSyncLogic.applySseFavorites(s1, listOf(FavoriteItem("agent", "default:a1")))
        state = ChatSyncLogic.completeFavoriteToggleFailure(
            state = s2,
            sessionGeneration = s2.sessionGeneration,
            key = "agent:default:a1",
            attemptedOn = true,
        )
        assertTrue(state.favoriteIntents.isEmpty())
        assertEquals(setOf("agent:default:a1"), state.visibleFavorites)
    }

    @Test
    fun `bug7 session reset clears pending intents and ignores stale favorites, GET, and sends`() {
        var state = ChatSyncState(
            sessionGeneration = 1L,
            favoritesSupported = true,
            serverFavorites = setOf("agent:default:a1"),
        )
        val (s1, _) = ChatSyncLogic.beginFavoriteToggle(state, "agent:default:a2")
        val (s2, oldFetchToken) = ChatSyncLogic.beginConversationsFetch(s1)
        val oldGen = s2.sessionGeneration

        state = ChatSyncLogic.resetForSessionEnd(s2)
        assertTrue(state.favoriteIntents.isEmpty())
        assertTrue(state.serverFavorites.isEmpty())
        assertEquals(oldGen + 1L, state.sessionGeneration)

        val afterLateFav = ChatSyncLogic.completeFavoriteToggleSuccess(
            state = state,
            sessionGeneration = oldGen,
            key = "agent:default:a2",
            appliedOn = true,
        )
        assertEquals(state, afterLateFav)

        val afterLateSend = ChatSyncLogic.recordAgentMessage(
            state = state,
            sessionGeneration = oldGen,
            peer = "default:a1",
            at = "2026-12-28T10:00:00Z",
            text = "Late send response",
            direction = "sent",
            from = "operator",
            filesCount = 0,
            incrementUnread = false,
        )
        assertEquals(state, afterLateSend)

        val afterLateGet = ChatSyncLogic.applyConversationsResponse(
            state = state,
            token = oldFetchToken,
            response = ConversationsActivityResponse(
                agents = listOf(AgentConversationSummary(peer = "default:a1", lastAt = "2026-12-28T10:00:00Z")),
                favorites = listOf(FavoriteItem("agent", "default:a1")),
            ),
        )
        assertEquals(state, afterLateGet)
    }

    @Test
    fun `item4 compares full Instant precision including nanoseconds`() {
        val summaries = ChatSyncLogic.upsertAgentSummary(
            current = emptyList(),
            peer = "default:a1",
            at = "2026-12-28T10:00:00.000000900Z",
            text = "Newer by 800ns",
            direction = "received",
            from = "a1",
            filesCount = 0,
            incrementUnread = true,
        )
        // Same millisecond, 800ns earlier -> must NOT overwrite newer preview
        val updated = ChatSyncLogic.upsertAgentSummary(
            current = summaries,
            peer = "default:a1",
            at = "2026-12-28T10:00:00.000000100Z",
            text = "Older by 800ns",
            direction = "sent",
            from = "operator",
            filesCount = 0,
            incrementUnread = false,
        )
        assertEquals("Newer by 800ns", updated[0].lastText)
        assertEquals("2026-12-28T10:00:00.000000900Z", updated[0].lastAt)
    }

    @Test
    fun `item5 marking chat read while GET is in flight ignores stale GET unreads`() {
        var state = ChatSyncState(
            agentSummaries = listOf(
                AgentConversationSummary(peer = "default:a1", lastAt = "2026-12-28T10:00:00Z", unread = 3),
            ),
            groupSummaries = listOf(
                GroupConversationSummary(namespace = "default", name = "ops", lastAt = "2026-12-28T10:00:00Z", unread = 2),
            ),
        )
        val (s1, getToken) = ChatSyncLogic.beginConversationsFetch(state)
        state = ChatSyncLogic.markAgentRead(s1, "default:a1")
        state = ChatSyncLogic.markGroupRead(state, "default:ops")
        assertEquals(0, state.agentSummaries.first().unread)
        assertEquals(0, state.groupSummaries.first().unread)

        // One brand-new SSE unread arrives in group ops AFTER marking read
        state = ChatSyncLogic.recordGroupMessage(
            state = state,
            namespace = "default",
            name = "ops",
            at = "2026-12-28T10:01:00Z",
            text = "After read",
            direction = "received",
            from = "a1",
            filesCount = 0,
            incrementUnread = true,
        )

        // In-flight GET started BEFORE markRead returns old unread counts (3 and 2)
        state = ChatSyncLogic.applyConversationsResponse(
            state = state,
            token = getToken,
            response = ConversationsActivityResponse(
                agents = listOf(
                    AgentConversationSummary(peer = "default:a1", lastAt = "2026-12-28T10:00:00Z", unread = 3),
                ),
                groups = listOf(
                    GroupConversationSummary(namespace = "default", name = "ops", lastAt = "2026-12-28T10:00:00Z", unread = 2),
                ),
            ),
        )
        // Agent stays 0 (not 3!); Group becomes 1 (only the post-read SSE, not 2+1=3!)
        assertEquals(0, state.agentSummaries.first { it.peer == "default:a1" }.unread)
        assertEquals(1, state.groupSummaries.first { it.groupId == "default:ops" }.unread)
    }

    @Test
    fun `item2_and_item3 scroll anchor ignores removals above and skips next visible if it also overtook`() {
        val oldWithApproval = listOf("h", "s", "wait_1", "a1", "a2", "a3", "a4", "a5")
        // Item 2: approval above disappears; a3 shifts from index 5 to 4 without overtaking anything -> null
        val afterRemoval = listOf("h", "s", "a1", "a2", "a3", "a4", "a5")
        assertEquals(
            null,
            dev.koine.android.ui.chats.computeScrollAnchorAfterReorder(
                oldOrder = oldWithApproval,
                newOrder = afterRemoval,
                prevFirstVisibleKey = "a3",
                wasScrolledDown = true,
            ),
        )

        // Item 3: BOTH a3 (first visible) AND a4 (next visible) overtake to top -> must anchor to a5!
        val afterDoubleOvertake = listOf("h", "s", "a3", "a4", "a1", "a2", "a5")
        assertEquals(
            afterDoubleOvertake.indexOf("a5"),
            dev.koine.android.ui.chats.computeScrollAnchorAfterReorder(
                oldOrder = afterRemoval,
                newOrder = afterDoubleOvertake,
                prevFirstVisibleKey = "a3",
                wasScrolledDown = true,
            ),
        )
    }
}
