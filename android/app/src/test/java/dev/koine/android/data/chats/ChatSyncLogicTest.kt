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
import java.time.Instant

class ChatSyncLogicTest {

    @Test
    fun `bug1 stale GET conversations does not overwrite newer confirmed favorite or SSE favorites`() {
        var state = ChatSyncState(
            favoritesSupported = true,
            serverFavorites = emptySet(),
        )
        // GET /conversations starts before the user stars a chat
        val (s1, getToken) = ChatSyncLogic.beginConversationsFetch(state, nowMs = 1_000L)
        state = s1

        // User stars agent:default:a1 and PUT confirms while GET is still in flight
        val (s2, nextOn) = ChatSyncLogic.beginFavoriteToggle(state, "agent:default:a1")
        assertTrue(nextOn)
        state = ChatSyncLogic.completeFavoriteToggleSuccess(
            state = s2,
            sessionGeneration = s2.sessionGeneration,
            key = "agent:default:a1",
            appliedOn = true,
        )
        assertEquals(setOf("agent:default:a1"), state.visibleFavorites)

        // Late GET /conversations returns empty favorites list from before the PUT
        state = ChatSyncLogic.applyConversationsResponse(
            state = state,
            token = getToken,
            response = ConversationsActivityResponse(favorites = emptyList()),
        )
        // Must NOT wipe out the confirmed favorite!
        assertEquals(setOf("agent:default:a1"), state.visibleFavorites)

        // Also test SSE favorites arriving while a second GET is in flight
        val (s3, getToken2) = ChatSyncLogic.beginConversationsFetch(state, nowMs = 2_000L)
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
    fun `bug2 out of order GET is discarded and SSE newer summary survives GET in flight`() {
        val t0 = Instant.parse("2026-12-28T10:00:00Z").toEpochMilli()
        var state = ChatSyncState()

        // Two concurrent GETs start: GET #1 and GET #2
        val (s1, tok1) = ChatSyncLogic.beginConversationsFetch(state, nowMs = t0)
        val (s2, tok2) = ChatSyncLogic.beginConversationsFetch(s1, nowMs = t0 + 500L)
        state = s2

        // An SSE message arrives for a1 while GETs are in flight
        state = state.copy(
            agentSummaries = ChatSyncLogic.upsertAgentSummary(
                current = state.agentSummaries,
                peer = "default:a1",
                at = "2026-12-28T10:00:05Z",
                text = "Fresh from SSE",
                direction = "received",
                from = "a1",
                filesCount = 0,
                incrementUnread = true,
            ),
        )

        // GET #2 returns with older snapshot for a1 (10:00:01Z) and another chat a2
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

        // Late GET #1 returns with even older data -> must be completely discarded!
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

        // SSE message carries only group name ("ops") and peer "<ns>:<agent>"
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
        // Agent reply arrived via SSE at 10:00:05Z (note different offset/precision formats too)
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

        // HTTP response for our earlier sent message (10:00:01Z) arrives afterwards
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

        // An older unread message (10:00:02Z) arrives out of order -> preview stays newer, unread increments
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

        // Suppose SSE already confirmed server saved it before HTTP response dropped
        val s2 = ChatSyncLogic.applySseFavorites(s1, listOf(FavoriteItem("agent", "default:a1")))
        // Now the HTTP call fails (timeout/lost response): clearing intent must NOT remove serverFavorites!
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
    fun `bug7 session reset clears pending intents and ignores stale session callbacks`() {
        var state = ChatSyncState(
            sessionGeneration = 1L,
            favoritesSupported = true,
            serverFavorites = setOf("agent:default:a1"),
        )
        val (s1, _) = ChatSyncLogic.beginFavoriteToggle(state, "agent:default:a2")
        val (s2, oldFetchToken) = ChatSyncLogic.beginConversationsFetch(s1)
        val oldGen = s2.sessionGeneration

        // User logs out -> state resets and sessionGeneration advances
        state = ChatSyncLogic.resetForSessionEnd(s2)
        assertTrue(state.favoriteIntents.isEmpty())
        assertTrue(state.serverFavorites.isEmpty())
        assertEquals(oldGen + 1L, state.sessionGeneration)

        // Late favorite completion and late GET from previous session are ignored
        val afterLateFav = ChatSyncLogic.completeFavoriteToggleSuccess(
            state = state,
            sessionGeneration = oldGen,
            key = "agent:default:a2",
            appliedOn = true,
        )
        assertEquals(state, afterLateFav)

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
}
