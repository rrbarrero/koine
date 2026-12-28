package dev.koine.android.data.push

import dev.koine.android.data.model.AgentConversationSummary
import dev.koine.android.data.model.ConversationsActivityResponse
import dev.koine.android.data.model.GroupConversationSummary
import org.junit.Assert.*
import org.junit.Test

class MessageNotificationsTest {
    private val time = "2026-12-27T20:00:00Z"
    private val agent = AgentConversationSummary("a:alpha", time, 2)
    private val group = GroupConversationSummary("b", "alpha", time, 1)
    private val activity = ConversationsActivityResponse(listOf(agent), listOf(group))
    private val active = mapOf("agent:a:alpha" to (2 to time), "group:b:alpha" to (1 to time))

    @Test
    fun pushPostsSeparateChatsAndOnlyAlertsForChanges() {
        val first = reconcileMessages(activity, emptyMap(), null, push = true)
        assertEquals(active.keys, first.post.map { it.target.key }.toSet())
        assertTrue(first.summary)
        assertTrue(reconcileMessages(activity, active, null, push = true).post.isEmpty())
        val next = activity.copy(agents = listOf(agent.copy(unread = 3)))
        assertEquals("agent:a:alpha", reconcileMessages(next, active, null, true).post.single().target.key)
    }

    @Test
    fun visibleChatIsSuppressedAndLastReadRemovesSummary() {
        val one = reconcileMessages(activity, active, "agent:a:alpha", true)
        assertEquals(setOf("agent:a:alpha"), one.cancel)
        assertTrue(one.post.isEmpty())
        assertTrue(one.summary)
        val read = activity.copy(groups = listOf(group.copy(unread = 0)))
        val last = reconcileMessages(read, active, "agent:a:alpha", false)
        assertEquals(active.keys, last.cancel)
        assertTrue(last.unread.isEmpty())
        assertFalse(last.summary)
    }

    @Test
    fun refreshOnlyCancelsAndRespectsFullNamespace() {
        val changed = activity.copy(agents = listOf(agent.copy(peer = "b:alpha")))
        val result = reconcileMessages(changed, active, null, false)
        assertTrue(result.post.isEmpty())
        assertEquals(setOf("agent:a:alpha"), result.cancel)
        assertEquals(setOf("agent:b:alpha", "group:b:alpha"), result.unread)
    }
}
