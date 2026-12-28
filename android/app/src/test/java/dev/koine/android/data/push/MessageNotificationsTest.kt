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

    private val visibleCounts = active.mapValues { it.value.first }

    @Test
    fun pushPostsSeparateChatsAndOnlyAlertsForChanges() {
        val first = reconcileMessages(activity, emptyMap(), null, push = true, notified = emptyMap())
        assertEquals(active.keys, first.post.map { it.target.key }.toSet())
        assertTrue(first.summary)
        assertTrue(reconcileMessages(activity, visibleCounts, null, push = true, notified = active).post.isEmpty())
        val next = activity.copy(agents = listOf(agent.copy(unread = 3)))
        assertEquals("agent:a:alpha", reconcileMessages(next, visibleCounts, null, true, active).post.single().target.key)
    }

    @Test
    fun visibleChatIsSuppressedAndLastReadRemovesSummary() {
        val one = reconcileMessages(activity, visibleCounts, "agent:a:alpha", true, active)
        assertEquals(setOf("agent:a:alpha"), one.cancel)
        assertTrue(one.post.isEmpty())
        assertTrue(one.summary)
        val read = activity.copy(groups = listOf(group.copy(unread = 0)))
        val last = reconcileMessages(read, visibleCounts, "agent:a:alpha", false, active)
        assertEquals(active.keys, last.cancel)
        assertTrue(last.counts.keys.isEmpty())
        assertFalse(last.summary)
    }

    @Test
    fun refreshOnlyCancelsAndRespectsFullNamespace() {
        val changed = activity.copy(agents = listOf(agent.copy(peer = "b:alpha")))
        val result = reconcileMessages(changed, visibleCounts, null, false, active)
        assertTrue(result.post.isEmpty())
        assertEquals(setOf("agent:a:alpha"), result.cancel)
        assertEquals(setOf("agent:b:alpha", "group:b:alpha"), result.counts.keys)
    }

    @Test
    fun dismissalOnlySuppressesTheSameMessage() {
        val history = mapOf("agent:a:alpha" to (2 to time))
        val next = reconcileMessages(activity, emptyMap(), null, true, history)
        assertEquals(setOf("group:b:alpha"), next.alert)
        assertEquals("group:b:alpha", next.post.single().target.key)
        val newer = agent.copy(lastAt = "2026-12-27T20:01:00Z", unread = 1)
        val again = reconcileMessages(ConversationsActivityResponse(listOf(newer)), emptyMap(), null, true, history)
        assertEquals(history.keys, again.alert)
        assertEquals(1, again.post.single().count)
    }

    @Test
    fun lowerCountWithoutNewMessageUpdatesSilentlyOnlyWhenVisible() {
        val changed = activity.copy(agents = listOf(agent.copy(unread = 1)))
        val update = reconcileMessages(changed, visibleCounts, null, true, active)
        assertEquals(1, update.post.single().count)
        assertTrue(update.alert.isEmpty())
        assertTrue(reconcileMessages(changed, emptyMap(), null, true, active).post.isEmpty())
    }
}
