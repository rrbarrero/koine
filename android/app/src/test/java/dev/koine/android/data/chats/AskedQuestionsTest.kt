package dev.koine.android.data.chats

import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.AgentConversationSummary
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.data.model.AskedQuestion
import dev.koine.android.data.model.ConversationsActivityResponse
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Messages that wait for the operator's answer (API contract 5.0). Invented data. */
class AskedQuestionsTest {

    private fun chat(n: Int, askedMinute: Int? = null) = AgentConversationSummary(
        peer = "team:m-$n",
        lastAt = "2027-01-01T10:%02d:00Z".format(n),
        lastText = "last $n",
        questions = if (askedMinute == null) 0 else 1,
        asked = askedMinute?.let { AskedQuestion("2027-01-01T09:%02d:00Z".format(it), "m-$n", "question $n") },
    )

    private fun sections(
        chats: List<AgentConversationSummary>,
        approvals: List<ApprovalItem> = emptyList(),
        favorites: Set<String> = emptySet(),
        showOffline: Boolean = true,
    ) = ChatLogic.buildChatListSections(
        agentSummaries = chats,
        groupSummaries = emptyList(),
        groups = emptyList(),
        cards = chats.associate { it.peer to AgentCard(id = it.peer.substringAfter(':'), namespace = "team", kind = "claude") },
        hostLabels = emptyMap(),
        approvals = approvals,
        favorites = favorites,
        showOfflineAgents = showOffline,
        nowMs = 0L,
    )

    @Test
    fun theFiveAskedFirstGoOnTopAndTheOthersStayInTheirPlaceMarked() {
        val chats = (1..7).map { chat(it, askedMinute = 30 - it) } + chat(8)
        val s = sections(chats, favorites = setOf("agent:team:m-7"))
        assertEquals(listOf(7, 6, 5, 4, 3).map { "team:m-$it" }, s.asking.map { it.target.key.removePrefix("agent:") })
        assertEquals(listOf(8, 2, 1).map { "agent:team:m-$it" }, s.recent.map { it.target.key })
        assertEquals(listOf(null, "question 2", "question 1"), s.recent.map { it.asked?.text })
        assertTrue("shown once", s.favorites.isEmpty())
    }

    @Test
    fun oneThatAlsoWaitsForAnApprovalHasBothRowsAndOfflineOnesShow() {
        val approval = ApprovalItem(id = "a1", agent = "team:m-1", expiresAt = "2027-01-01T11:00:00Z")
        val s = sections(listOf(chat(1, askedMinute = 5), chat(2)), listOf(approval), showOffline = false)
        assertEquals(1, s.waiting.size)
        assertEquals("question 1", s.asking.single().asked?.text)
        assertNull("it opens the chat, not the approval", s.asking.single().waitingApproval)
        assertTrue("the offline one that asks nothing stays hidden", s.recent.isEmpty())
    }

    @Test
    fun aQuestionThatArrivesDuringARequestIsKeptAndAnAnsweredOneIsNot() {
        var state = ChatSyncState(agentSummaries = listOf(chat(1)))
        val (begun, token) = ChatSyncLogic.beginConversationsFetch(state)
        state = ChatSyncLogic.recordAgentMessage(
            begun, peer = "team:m-1", at = "2027-01-01T10:30:00Z", text = "which one?",
            direction = "received", from = "m-1", filesCount = 0, incrementUnread = true,
        )
        state = ChatSyncLogic.recordQuestion(state, "agent:team:m-1", AskedQuestion("2027-01-01T10:30:00Z", "m-1", "which one?"))
        state = ChatSyncLogic.applyConversationsResponse(state, token, ConversationsActivityResponse(agents = listOf(chat(1))))
        assertEquals("which one?", state.agentSummaries.single().asked?.text)
        assertEquals(1, state.agentSummaries.single().questions)

        val (again, later) = ChatSyncLogic.beginConversationsFetch(state)
        state = ChatSyncLogic.applyConversationsResponse(
            again, later, ConversationsActivityResponse(agents = listOf(chat(1).copy(lastAt = "2027-01-01T10:30:00Z"))),
        )
        assertNull(state.agentSummaries.single().asked)
    }
}
