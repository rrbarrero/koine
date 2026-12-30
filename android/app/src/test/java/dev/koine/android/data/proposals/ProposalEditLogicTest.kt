package dev.koine.android.data.proposals

import dev.koine.android.data.model.Proposal
import dev.koine.android.data.model.ProposalItem
import dev.koine.android.data.model.ProposalSnapshot
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ProposalEditLogicTest {

    @Test
    fun deleteGroupIsNotEditable() {
        val deleteProposal = Proposal(
            id = "pr-del",
            agent = "team:m-ann",
            items = listOf(ProposalItem(kind = "delete_group", group = "ops")),
            version = "v1",
        )
        assertFalse(ProposalEditLogic.isEditable(deleteProposal))
    }

    @Test
    fun unknownKindStaysKeptUntilRemovedManually() {
        val proposal = Proposal(
            id = "pr-mixed",
            agent = "team:m-ann",
            items = listOf(
                ProposalItem(kind = "set_role", agent = "m-bob", role = "Deploys"),
                ProposalItem(kind = "promote_agent", agent = "m-bob"),
            ),
            version = "v1",
        )
        assertTrue(ProposalEditLogic.isEditable(proposal))

        val draft = ProposalEditLogic.startDraft(proposal)
        assertTrue(draft.items[0].keep)
        assertTrue(draft.items[1].keep)
        assertTrue(draft.hasKeptUnknownKind)
        assertFalse(draft.canApprove)
        assertNull(draft.toApprovedChanges())

        val afterRemoval = ProposalEditLogic.toggleKeep(draft, index = 1, keep = false)
        assertFalse(afterRemoval.hasKeptUnknownKind)
        assertTrue(afterRemoval.canApprove)
        val changes = afterRemoval.toApprovedChanges()
        assertEquals(1, changes?.size)
        assertEquals("set_role", changes?.first()?.kind)
    }

    @Test
    fun toggleMemberCanOnlyRemoveNeverAdd() {
        val proposal = Proposal(
            id = "pr-members",
            agent = "team:m-ann",
            items = listOf(
                ProposalItem(
                    kind = "create_group",
                    group = "web",
                    description = "Site team",
                    members = listOf("m-ann", "m-bob"),
                ),
            ),
            version = "v1",
        )
        var draft = ProposalEditLogic.startDraft(proposal)
        // Attempting to add an unlisted member is ignored
        draft = ProposalEditLogic.toggleMember(draft, 0, "m-intruder", included = true)
        assertEquals(listOf("m-ann", "m-bob"), draft.items[0].members)

        // Removing an existing member works
        draft = ProposalEditLogic.toggleMember(draft, 0, "m-bob", included = false)
        assertEquals(listOf("m-ann"), draft.items[0].members)

        // Re-checking a previously proposed member restores it in original order
        draft = ProposalEditLogic.toggleMember(draft, 0, "m-bob", included = true)
        assertEquals(listOf("m-ann", "m-bob"), draft.items[0].members)
    }

    @Test
    fun overLimitUtf8DescriptionDisablesApprove() {
        val proposal = Proposal(
            id = "pr-desc",
            agent = "team:m-ann",
            items = listOf(
                ProposalItem(
                    kind = "describe_group",
                    group = "ops",
                    description = "Initial",
                    now = ProposalSnapshot(description = "Old"),
                ),
            ),
            version = "v1",
        )
        val draft = ProposalEditLogic.startDraft(proposal)
        assertTrue(draft.canApprove)

        // 2049 'á' = 4098 UTF-8 bytes (> 4096) even though UTF-16 length is 2049
        val tooLong = ProposalEditLogic.updateText(draft, 0, "á".repeat(2049))
        assertFalse(tooLong.allKeptTextsFit)
        assertFalse(tooLong.canApprove)

        val fits = ProposalEditLogic.updateText(draft, 0, "á".repeat(2048))
        assertTrue(fits.allKeptTextsFit)
        assertTrue(fits.canApprove)
    }

    @Test
    fun uncheckingAllItemsDisablesApprove() {
        val proposal = Proposal(
            id = "pr-one",
            agent = "team:m-ann",
            items = listOf(ProposalItem(kind = "set_role", agent = "m-bob", role = "QA")),
            version = "v1",
        )
        val draft = ProposalEditLogic.startDraft(proposal)
        val empty = ProposalEditLogic.toggleKeep(draft, 0, false)
        assertTrue(empty.keptItems.isEmpty())
        assertFalse(empty.canApprove)
    }

    @Test
    fun rebaseDraftUpdatesVersionAndNowWhilePreservingOperatorEdits() {
        val initial = Proposal(
            id = "pr-rebase",
            agent = "team:m-ann",
            items = listOf(
                ProposalItem(
                    kind = "set_role",
                    agent = "m-bob",
                    role = "Original proposal",
                    now = ProposalSnapshot(role = "Old current role"),
                ),
                ProposalItem(
                    kind = "add_members",
                    group = "ops",
                    members = listOf("m-ann", "m-bob", "m-cid"),
                ),
            ),
            version = "v1",
        )
        var draft = ProposalEditLogic.startDraft(initial)
        assertFalse(ProposalEditLogic.hasUnsavedChanges(initial, draft))

        draft = ProposalEditLogic.updateText(draft, 0, "Operator custom text")
        draft = ProposalEditLogic.toggleMember(draft, 1, "m-cid", included = false)
        assertTrue(ProposalEditLogic.hasUnsavedChanges(initial, draft))

        val latestFromServer = initial.copy(
            version = "v2",
            items = listOf(
                ProposalItem(
                    kind = "set_role",
                    agent = "m-bob",
                    role = "Original proposal",
                    now = ProposalSnapshot(role = "Updated current role on server"),
                    outOfDate = true,
                ),
                ProposalItem(
                    kind = "add_members",
                    group = "ops",
                    members = listOf("m-ann", "m-cid"),
                ),
            ),
        )

        val rebased = ProposalEditLogic.rebaseDraft(draft, latestFromServer)
        assertEquals("v2", rebased.baseVersion)
        assertEquals("Updated current role on server", rebased.items[0].original.now.role)
        // Operator's edited text is preserved
        assertEquals("Operator custom text", rebased.items[0].role)
        // Operator's member removal of m-cid is preserved and m-bob (gone from latest) is not re-added
        assertEquals(listOf("m-ann"), rebased.items[1].members)
        assertTrue(rebased.canApprove)
    }
}
