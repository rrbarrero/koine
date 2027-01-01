package dev.koine.android.data.norms

import dev.koine.android.data.model.AddNormRequest
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.data.model.GroupNorms
import dev.koine.android.data.model.Norm
import dev.koine.android.data.model.NormsOverview
import dev.koine.android.data.model.Proposal
import dev.koine.android.data.model.ProposalChange
import dev.koine.android.data.model.ProposalItem
import dev.koine.android.data.model.ProposalSnapshot
import dev.koine.android.data.proposals.ProposalEditLogic
import dev.koine.android.data.proposals.ProposalLogic
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The norms of the groups (API contract 5.3). Invented data. */
class NormLogicTest {

    private val ask = Norm("n1", "Pregunta antes de desplegar.", source = "msg-1", fromAgent = "team:m-1")
    private val test = Norm("n2", "Pasa las pruebas")
    private val overview = NormsOverview(
        groups = listOf(GroupNorms("team:web", listOf(ask, test)), GroupNorms("team:ops", listOf(Norm("n3", "Avisa")))),
        review = listOf("n2", "n3", "gone"),
        maxNorms = 3, maxLength = 30, staleDays = 90,
    )
    private val groups = listOf(
        GroupInfo("team:web", "team", "web", members = listOf("m-1", "m-2")),
        GroupInfo("team:ops", "team", "ops", members = listOf("m-1")),
        GroupInfo("other:web", "other", "web", members = listOf("m-1")),
    )

    @Test
    fun theLimitsAreTheOnesKoinedGives() {
        fun problem(text: String, id: String? = null) = NormLogic.problemOf(text, overview, "team:web", id)
        assertEquals(NormTextProblem.Empty, problem("  "))
        assertNull(problem("a".repeat(30)))
        assertEquals(NormTextProblem.TooLong, problem("a".repeat(31)))
        // UTF-16 units: an emoji counts as two.
        assertNull(problem("\uD83D\uDE00".repeat(15)))
        assertEquals(NormTextProblem.TooLong, problem("\uD83D\uDE00".repeat(16)))
        assertEquals(NormTextProblem.Repeated, problem("pregunta ANTES de desplegar"))
        assertNull(problem("pregunta ANTES de desplegar", "n1"))
    }

    @Test
    fun theOnesToReviewComeByGroup() {
        assertEquals(listOf("team:web" to listOf(test), "team:ops" to listOf(Norm("n3", "Avisa"))), NormLogic.toReview(overview))
        assertTrue(NormLogic.toReview(null).isEmpty())
    }

    @Test
    fun aMessageGivesANormToItsGroupOrToTheOnesOfItsAgent() {
        assertEquals(listOf("team:web", "team:ops"), NormLogic.groupsFor(ChatMessage("m", peer = "team:m-1"), groups))
        assertEquals(listOf("team:ops"), NormLogic.groupsFor(ChatMessage("m", peer = "team:m-1", group = "ops"), groups))
        assertTrue(NormLogic.groupsFor(ChatMessage("m", peer = "team:m-9"), groups).isEmpty())
    }

    @Test
    fun theWordsOfAnAgentAreItsOwnOnlyUntilTheyAreRewritten() {
        val draft = NormLogic.draftFrom(ChatMessage("msg-9", peer = "team:m-2", text = "Avisa\n antes "), listOf("team:web"))
        assertEquals("Avisa antes", draft.text)
        fun added(text: String) = (NormLogic.changeOf(draft, text, "team:web", null) as NormChange.Add).request
        assertEquals(AddNormRequest("team:web", "Avisa antes", null, "msg-9", "team:m-2"), added("Avisa antes "))
        assertEquals(AddNormRequest("team:web", "Avisa siempre", null, "msg-9", null), added("Avisa siempre"))
        val mine = ChatMessage("msg-8", peer = "team:m-2", direction = "sent", text = "Avisa")
        assertNull(NormLogic.draftFrom(mine, listOf("team:web")).fromAgent)
    }

    @Test
    fun savingWithoutChangesConfirmsWhatWasRead() {
        val draft = NormDraft(listOf("team:web"), ask)
        assertEquals(NormChange.Keep(listOf(ask)), NormLogic.changeOf(draft, ask.text, "team:web", null))
        assertEquals(NormChange.Reword("n1", "Otra"), NormLogic.changeOf(draft, "Otra", "team:web", null))
    }

    @Test
    fun undoIsTheOppositeChange() {
        val again = AddNormRequest("team:web", ask.text, null, "msg-1", "team:m-1")
        assertEquals(NormChange.Add(again), NormLogic.undoOf(NormChange.Delete("n1"), overview, null))
        assertEquals(NormChange.Reword("n1", ask.text), NormLogic.undoOf(NormChange.Reword("n1", "x"), overview, null))
        val saved = Norm("n9", "x")
        assertEquals(
            NormChange.Delete("n9"),
            NormLogic.undoOf(NormChange.Add(AddNormRequest("team:web", "x")), overview, saved),
        )
        assertEquals(
            NormChange.Add(again.copy(replaces = "n9")),
            NormLogic.undoOf(NormChange.Add(AddNormRequest("team:web", "x", replaces = "n1")), overview, saved),
        )
        // The former one is not known, so deleting the new one would lose it.
        assertNull(NormLogic.undoOf(NormChange.Add(AddNormRequest("team:web", "x", replaces = "gone")), overview, saved))
        assertNull(NormLogic.undoOf(NormChange.Keep(listOf(ask)), overview, null))
    }

    @Test
    fun theMembersWhoseKoineIsOldAreNamed() {
        val cards = mapOf("team:m-1" to AgentCard("m-1", "team", norms = true), "team:m-2" to AgentCard("m-2", "team"))
        assertEquals(listOf("m-2"), NormLogic.membersWithout(groups[0], cards).map { it.id })
    }

    private val proposal = Proposal(
        id = "p1", agent = "team:m-1", version = "v1",
        items = listOf(
            ProposalItem(kind = "add_norm", group = "web", text = "Uno", norms = listOf(ask)),
            ProposalItem(kind = "add_norm", group = "web", text = "Dos", norms = listOf(ask)),
            ProposalItem(kind = "reword_norm", group = "web", norm = "n1", text = "Tres", now = ProposalSnapshot(norm = ask.text)),
            ProposalItem(kind = "remove_norm", group = "web", norm = "n2", now = ProposalSnapshot(norm = test.text)),
        ),
    )

    @Test
    fun aProposalSendsOnlyTheFieldsOfTheContract() {
        assertTrue(ProposalLogic.canApproveAsIs(proposal))
        assertEquals(
            listOf(
                ProposalChange("add_norm", group = "web", text = "Uno"),
                ProposalChange("add_norm", group = "web", text = "Dos"),
                ProposalChange("reword_norm", group = "web", norm = "n1", text = "Tres"),
                ProposalChange("remove_norm", group = "web", norm = "n2"),
            ),
            ProposalLogic.changesOf(proposal.items),
        )
    }

    @Test
    fun severalNewNormsKeepEachItsOwnEditWhenTheProposalChanges() {
        var draft = ProposalEditLogic.startDraft(proposal, maxNormLength = 10)
        draft = ProposalEditLogic.updateText(draft, 1, "Dos\nbis")
        draft = ProposalEditLogic.toggleKeep(draft, 0, false)
        assertTrue(ProposalEditLogic.hasUnsavedChanges(proposal, draft))
        val latest = proposal.copy(version = "v2", items = listOf(proposal.items[1], proposal.items[0], proposal.items[2]))
        val rebased = ProposalEditLogic.rebaseDraft(draft, latest)
        assertEquals(listOf("Dos bis", "Uno", "Tres"), rebased.items.map { it.text })
        assertEquals(listOf(true, false, true), rebased.items.map { it.keep })
        assertTrue(rebased.canApprove)
        assertFalse(ProposalEditLogic.updateText(rebased, 0, "once letras").canApprove)
        assertFalse(ProposalEditLogic.updateText(rebased, 0, " ").canApprove)
    }
}
