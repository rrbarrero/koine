package dev.koine.android.data.groups

import org.junit.Assert.assertEquals
import org.junit.Test

/** Invented data. */
class GroupOpenLogicTest {

    @Test
    fun thoseThatCanBeOpenedComeFirst() {
        val offline = listOf("unknown", "ready", "no_launcher", "ready").mapIndexed { i, state ->
            OfflineMember(agent = "team:m-$i", state = state)
        }
        assertEquals(listOf("m-1", "m-3", "m-0", "m-2"), GroupOpenLogic.ordered(offline).map { it.shownName })
    }

    @Test
    fun whatIsSentHasNoNamespaceNorAnEmptyMessage() {
        assertEquals(OpenGroupRequest(listOf("m-1")), GroupOpenLogic.request(setOf("team:m-1"), "  \n"))
        assertEquals("Go on", GroupOpenLogic.request(setOf("team:m-1"), " Go on ").firstMessage)
    }

    @Test
    fun anAgentThatConnectsIsOpenWhateverWasSaidBefore() {
        assertEquals(MemberOpening.Online, GroupOpenLogic.opening(online = true, refusal = "why", late = true))
        assertEquals(MemberOpening.Refused("why"), GroupOpenLogic.opening(online = false, refusal = "why", late = true))
        assertEquals(MemberOpening.NoAnswer, GroupOpenLogic.opening(online = false, refusal = null, late = true))
        assertEquals(MemberOpening.Opening, GroupOpenLogic.opening(online = false, refusal = null, late = false))
    }
}
