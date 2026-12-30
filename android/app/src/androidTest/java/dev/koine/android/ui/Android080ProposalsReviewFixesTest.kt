package dev.koine.android.ui

import androidx.activity.compose.BackHandler
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.junit4.StateRestorationTester
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTextReplacement
import androidx.test.platform.app.InstrumentationRegistry
import dev.koine.android.R
import dev.koine.android.data.model.Proposal
import dev.koine.android.data.model.ProposalItem
import dev.koine.android.data.model.ProposalOpenTask
import dev.koine.android.data.model.ProposalSnapshot
import dev.koine.android.data.model.ProposalsOverview
import dev.koine.android.data.model.RoleRecord
import dev.koine.android.ui.proposals.ProposalsScreen
import dev.koine.android.ui.proposals.RoleEditorDialog
import dev.koine.android.ui.theme.KoineTheme
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Rule
import org.junit.Test

/**
 * Emulator tests for the 5 review fixes on Proposals & Roles UI:
 * 1. Back / arrow / Cancel while editing confirms discard and returns to list without closing ProposalsScreen.
 * 2. State restoration (rotation) preserves editingDraft, rejectingProposal (+ reason), and deletingProposal.
 * 3. RoleEditorDialog preserves typed text when server role changes and displays a warning.
 * 4. Dialog errors (reject / delete_group) show inline on network/400 without losing reason, and close dialog on 409/404.
 * 5. Version change during edit disables Approve until operator clicks Review against current, preserving edits.
 */
class Android080ProposalsReviewFixesTest {

    @get:Rule
    val composeRule = createComposeRule()

    private val context get() = InstrumentationRegistry.getInstrumentation().targetContext

    private fun sampleOverview(): ProposalsOverview = ProposalsOverview(
        open = listOf(
            Proposal(
                id = "pr-edit-1",
                agent = "team:m-ann",
                state = "open",
                reason = "Update Bob role",
                items = listOf(
                    ProposalItem(
                        kind = "set_role",
                        agent = "m-bob",
                        role = "Original proposed role",
                        now = ProposalSnapshot(role = "Old role"),
                    ),
                ),
                version = "v1",
            ),
            Proposal(
                id = "pr-del-1",
                agent = "team:m-bob",
                state = "open",
                reason = "Retire ops",
                items = listOf(
                    ProposalItem(
                        kind = "delete_group",
                        group = "ops",
                        now = ProposalSnapshot(
                            members = listOf("m-ann", "m-bob"),
                            openTasks = listOf(ProposalOpenTask("t1", "Rotate keys")),
                        ),
                    ),
                ),
                version = "v2",
            ),
        ),
    )

    @Test
    fun fix1_backAndCancelWhileEditingConfirmDiscardAndReturnToList() {
        var proposalsClosed = false

        composeRule.setContent {
            KoineTheme {
                // Outer BackHandler mimicking MainActivity closing ProposalsScreen
                BackHandler { proposalsClosed = true }
                ProposalsScreen(
                    overview = sampleOverview(),
                    cards = emptyMap(),
                    groups = emptyList(),
                    isLoading = false,
                    loadErrorMessage = null,
                    actionErrorMessage = null,
                    decidingIds = emptySet(),
                    onRefresh = {},
                    onDismissActionError = {},
                    onApprove = { _, _, _ -> },
                    onReject = { _, _, _ -> },
                    onBack = { proposalsClosed = true },
                )
            }
        }

        // Open Edit and modify text
        composeRule.onNodeWithTag("proposal_edit_pr-edit-1").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("proposal_edit_text_0").performTextReplacement("Unsaved edit")
        composeRule.waitForIdle()

        // Tap top-bar Back arrow -> asks confirmation, does NOT close ProposalsScreen
        composeRule.onNodeWithTag("proposal_edit_back_btn").performClick()
        composeRule.waitForIdle()
        assertFalse(proposalsClosed)
        composeRule.onNodeWithTag("proposal_edit_discard_confirm").assertIsDisplayed()

        // Tap Keep editing -> stays in edit screen with unsaved text intact
        composeRule.onNodeWithTag("proposal_edit_keep_editing").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Unsaved edit").assertIsDisplayed()

        // Tap Cancel -> confirm Discard -> returns to list (NOT closing ProposalsScreen)
        composeRule.onNodeWithTag("proposal_edit_cancel_btn").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("proposal_edit_discard_confirm").performClick()
        composeRule.waitForIdle()
        assertFalse(proposalsClosed)
        composeRule.onNodeWithTag("proposal_card_pr-edit-1").assertIsDisplayed()
    }

    @Test
    fun fix2_rotationPreservesEditingDraftAndRejectDialog() {
        val restorationTester = StateRestorationTester(composeRule)

        restorationTester.setContent {
            KoineTheme {
                ProposalsScreen(
                    overview = sampleOverview(),
                    cards = emptyMap(),
                    groups = emptyList(),
                    isLoading = false,
                    loadErrorMessage = null,
                    actionErrorMessage = null,
                    decidingIds = emptySet(),
                    onRefresh = {},
                    onDismissActionError = {},
                    onApprove = { _, _, _ -> },
                    onReject = { _, _, _ -> },
                    onBack = {},
                )
            }
        }

        // Open Edit, type text, simulate rotation (state restoration)
        composeRule.onNodeWithTag("proposal_edit_pr-edit-1").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("proposal_edit_text_0").performTextReplacement("Survives rotation")
        composeRule.waitForIdle()

        restorationTester.emulateSavedInstanceStateRestore()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("proposal_edit_text_0").assertIsDisplayed()
        composeRule.onNodeWithText("Survives rotation").assertIsDisplayed()

        // Discard back to list, open Reject dialog, type reason, simulate rotation
        composeRule.onNodeWithTag("proposal_edit_cancel_btn").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("proposal_edit_discard_confirm").performClick()
        composeRule.waitForIdle()

        composeRule.onNodeWithTag("proposal_reject_pr-edit-1").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("reject_reason_input").performTextReplacement("Reason survives rotation")
        composeRule.waitForIdle()

        restorationTester.emulateSavedInstanceStateRestore()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("reject_reason_input").assertIsDisplayed()
        composeRule.onNodeWithText("Reason survives rotation").assertIsDisplayed()
    }

    @Test
    fun fix3_roleEditorKeepsTypedTextAndWarnsWhenServerRoleChanges() {
        var currentRole by mutableStateOf(
            RoleRecord(agent = "team:m-bob", role = "Initial role", updatedAt = "2026-12-30T10:00:00Z", updatedBy = "admin"),
        )

        composeRule.setContent {
            KoineTheme {
                RoleEditorDialog(
                    agentIdentity = "team:m-bob",
                    agentDisplayName = "Bob",
                    currentRole = currentRole,
                    isSaving = false,
                    errorMessage = null,
                    onDismiss = {},
                    onSave = { _, _ -> },
                )
            }
        }

        composeRule.onNodeWithTag("role_editor_input").performTextReplacement("My edited role text")
        composeRule.waitForIdle()

        // Server role changes via SSE while editing
        composeRule.runOnIdle {
            currentRole = currentRole.copy(role = "Changed remotely on server")
        }
        composeRule.waitForIdle()

        // Typed text MUST remain intact and warning banner MUST be displayed
        composeRule.onNodeWithText("My edited role text").assertIsDisplayed()
        composeRule.onNodeWithTag("role_editor_server_changed_warn").assertIsDisplayed()
    }

    @Test
    fun fix4_dialogErrorsShowInlineOnNetworkAndCloseOnConflict() {
        var actionError by mutableStateOf<String?>(null)
        var attempt = 0

        composeRule.setContent {
            KoineTheme {
                ProposalsScreen(
                    overview = sampleOverview(),
                    cards = emptyMap(),
                    groups = emptyList(),
                    isLoading = false,
                    loadErrorMessage = null,
                    actionErrorMessage = actionError,
                    decidingIds = emptySet(),
                    onRefresh = {},
                    onDismissActionError = { actionError = null },
                    onApprove = { _, _, _ -> },
                    onReject = { _, _, onDone ->
                        attempt++
                        if (attempt == 1) {
                            // Network error: keep dialog open and show error inside dialog
                            actionError = context.getString(R.string.proposals_error_network_uncertain)
                            onDone(ProposalActionOutcome.InlineError)
                        } else {
                            // 409 Conflict: close dialog and show error on list
                            actionError = context.getString(R.string.proposals_error_conflict)
                            onDone(ProposalActionOutcome.ConflictOrNotFound)
                        }
                    },
                    onBack = {},
                )
            }
        }

        composeRule.onNodeWithTag("proposal_reject_pr-edit-1").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("reject_reason_input").performTextReplacement("Keep this reason")
        composeRule.waitForIdle()

        // Attempt 1: Network error -> dialog stays open, error shown inside dialog, reason kept
        composeRule.onNodeWithTag("reject_confirm_btn").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("reject_dialog_error").assertIsDisplayed()
        composeRule.onNodeWithText("Keep this reason").assertIsDisplayed()

        // Attempt 2: 409 Conflict -> dialog closes, conflict error visible on list
        composeRule.onNodeWithTag("reject_confirm_btn").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("reject_reason_input").assertDoesNotExist()
        composeRule.onNodeWithText(context.getString(R.string.proposals_error_conflict)).assertIsDisplayed()
    }

    @Test
    fun fix5_versionChangeDisablesApproveUntilRebasedToCurrent() {
        var overview by mutableStateOf(sampleOverview())
        var submittedVersion: String? = null

        composeRule.setContent {
            KoineTheme {
                ProposalsScreen(
                    overview = overview,
                    cards = emptyMap(),
                    groups = emptyList(),
                    isLoading = false,
                    loadErrorMessage = null,
                    actionErrorMessage = null,
                    decidingIds = emptySet(),
                    onRefresh = {},
                    onDismissActionError = {},
                    onApprove = { proposal, _, onDone ->
                        submittedVersion = proposal.version
                        onDone(ProposalActionOutcome.Success)
                    },
                    onReject = { _, _, _ -> },
                    onBack = {},
                )
            }
        }

        composeRule.onNodeWithTag("proposal_edit_pr-edit-1").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("proposal_edit_text_0").performTextReplacement("Operator edited version")
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("proposal_edit_approve_btn").assertIsEnabled()

        // Server updates proposal version & current value
        composeRule.runOnIdle {
            overview = overview.copy(
                open = overview.open.map { p ->
                    if (p.id == "pr-edit-1") {
                        p.copy(
                            version = "v2-fresh",
                            items = listOf(
                                p.items.first().copy(now = ProposalSnapshot(role = "Fresh server current role")),
                            ),
                        )
                    } else {
                        p
                    }
                },
            )
        }
        composeRule.waitForIdle()

        // Approve button MUST be disabled until operator clicks "Review against current"
        composeRule.onNodeWithTag("proposal_edit_approve_btn").assertIsNotEnabled()
        composeRule.onNodeWithText(context.getString(R.string.proposals_edit_review_current)).performClick()
        composeRule.waitForIdle()

        // After rebasing: current state updated, user text preserved, Approve re-enabled & sends v2-fresh
        composeRule.onNodeWithText("Fresh server current role").assertIsDisplayed()
        composeRule.onNodeWithText("Operator edited version").assertIsDisplayed()
        composeRule.onNodeWithTag("proposal_edit_approve_btn").assertIsEnabled()
        composeRule.onNodeWithTag("proposal_edit_approve_btn").performClick()
        composeRule.waitForIdle()
        assertEquals("v2-fresh", submittedVersion)
    }

    @Test
    fun approveEditedConflictKeepsEditOpenWithTextAndOffersRebaseOrShowsGone() {
        var overview by mutableStateOf(sampleOverview())
        var actionError by mutableStateOf<String?>(null)
        var attempt = 0

        composeRule.setContent {
            KoineTheme {
                ProposalsScreen(
                    overview = overview,
                    cards = emptyMap(),
                    groups = emptyList(),
                    isLoading = false,
                    loadErrorMessage = null,
                    actionErrorMessage = actionError,
                    decidingIds = emptySet(),
                    onRefresh = {},
                    onDismissActionError = { actionError = null },
                    onApprove = { _, _, onDone ->
                        attempt++
                        actionError = context.getString(R.string.proposals_error_conflict)
                        onDone(ProposalActionOutcome.ConflictOrNotFound)
                        if (attempt == 1) {
                            // Simulate reload arriving with newer server version
                            overview = overview.copy(
                                open = overview.open.map { p ->
                                    if (p.id == "pr-edit-1") {
                                        p.copy(
                                            version = "v2-after-409",
                                            items = listOf(
                                                p.items.first().copy(now = ProposalSnapshot(role = "Updated on server")),
                                            ),
                                        )
                                    } else {
                                        p
                                    }
                                },
                            )
                        } else {
                            // Simulate reload where proposal was already decided
                            overview = overview.copy(open = overview.open.filterNot { it.id == "pr-edit-1" })
                        }
                    },
                    onReject = { _, _, _ -> },
                    onBack = {},
                )
            }
        }

        // Open Edit and type custom text
        composeRule.onNodeWithTag("proposal_edit_pr-edit-1").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("proposal_edit_text_0").performTextReplacement("Carefully edited text")
        composeRule.waitForIdle()

        // 409 on Approve my version -> edit screen MUST stay open with typed text & offer Review against current
        composeRule.onNodeWithTag("proposal_edit_approve_btn").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("proposal_edit_text_0").assertIsDisplayed()
        composeRule.onNodeWithText("Carefully edited text").assertIsDisplayed()
        composeRule.onNodeWithText(context.getString(R.string.proposals_edit_review_current)).assertIsDisplayed()
        composeRule.onNodeWithTag("proposal_edit_approve_btn").assertIsNotEnabled()

        // Rebase onto v2-after-409 and submit again -> 409 because already decided -> stays open showing gone warning
        composeRule.onNodeWithText(context.getString(R.string.proposals_edit_review_current)).performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("proposal_edit_approve_btn").assertIsEnabled()
        composeRule.onNodeWithTag("proposal_edit_approve_btn").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Carefully edited text").assertIsDisplayed()
        composeRule.onNodeWithText(context.getString(R.string.proposals_edit_gone)).assertIsDisplayed()
    }
}
