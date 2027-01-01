package dev.koine.android.data.approvals

import dev.koine.android.data.model.AdminAgentRecord
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ApprovalItem
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Test

/** Invented data. */
class ManagementLogicTest {

    private val record = AdminAgentRecord(id = "team:m-1")
    private fun card(kind: String, vararg approvals: String) =
        AgentCard(id = "m-1", namespace = "team", kind = kind, approvals = approvals.toList())

    @Test
    fun itShowsForThoseThatCanAskHereAndSaysWhatClaudeLacks() {
        assertEquals(ManagementAvailability.Available, ManagementLogic.availability(card("codex", "codex"), record))
        assertEquals(ManagementAvailability.Available, ManagementLogic.availability(card("claude", "claude"), record))
        assertEquals(ManagementAvailability.ClaudeNeedsHook, ManagementLogic.availability(card("claude"), record))
        assertEquals(ManagementAvailability.Hidden, ManagementLogic.availability(card("codex"), record))
        assertEquals(ManagementAvailability.Hidden, ManagementLogic.availability(card("claude", "claude"), record.copy(enabled = false)))
        assertEquals(ManagementAvailability.Hidden, ManagementLogic.availability(card("claude", "claude"), null))
        assertEquals(ManagementAvailability.Hidden, ManagementLogic.availability(null, record))
    }

    @Test
    fun whatIsLostIsCountedBefore() {
        val waiting = listOf("team:m-1", "team:m-1", "team:m-2").mapIndexed { i, a -> ApprovalItem(id = "a$i", agent = a, expiresAt = "2027-01-01T12:00:00Z") }
        val own = ApprovalPolicy(managed = false, conversations = mapOf("c-1" to false))
        assertEquals(ManagementWarning(1, 2), ManagementLogic.warning("team:m-1", own, turnOn = false, waiting))
        assertEquals(ManagementWarning(1, 0), ManagementLogic.warning("team:m-1", own, turnOn = true, waiting))
        assertFalse(ManagementLogic.warning("team:m-1", ApprovalPolicy(), turnOn = true, waiting).needed)
    }
}
