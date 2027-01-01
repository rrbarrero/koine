package dev.koine.android.ui

import android.graphics.Bitmap
import android.os.SystemClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextReplacement
import androidx.test.platform.app.InstrumentationRegistry
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.data.model.GroupNorms
import dev.koine.android.data.model.Norm
import dev.koine.android.data.model.NormsOverview
import dev.koine.android.data.model.Proposal
import dev.koine.android.data.model.ProposalItem
import dev.koine.android.data.model.ProposalSnapshot
import dev.koine.android.data.model.ProposalsOverview
import dev.koine.android.data.norms.NormChange
import dev.koine.android.data.norms.NormDraft
import dev.koine.android.data.norms.NormLogic
import dev.koine.android.data.starred.StarredLogic
import dev.koine.android.ui.chats.ChatThreadScreen
import dev.koine.android.ui.chats.GroupDetailSheet
import dev.koine.android.ui.norms.LocalNormActions
import dev.koine.android.ui.norms.NormActions
import dev.koine.android.ui.norms.NormEditorDialog
import dev.koine.android.ui.norms.NormNotice
import dev.koine.android.ui.proposals.ProposalsScreen
import dev.koine.android.ui.theme.KoineTheme
import java.io.File
import java.io.FileOutputStream
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test

/** The norms of a group, their review and the proposals about them (0.11.0). Invented data. */
class Android0110NormsTest {

    @get:Rule
    val composeRule = createComposeRule()

    private val instrumentation get() = InstrumentationRegistry.getInstrumentation()

    private val cards = (1..2).associate {
        "team:m-$it" to AgentCard(
            id = "m-$it", namespace = "team", alias = listOf("Ann", "Bob")[it - 1], kind = "claude", online = true, norms = it == 1,
        )
    }
    private val web = GroupInfo("team:web", "team", "web", alias = "Web", members = listOf("m-1", "m-2"))
    private val ops = GroupInfo("team:ops", "team", "ops", alias = "Sistemas", members = listOf("m-1"))
    private val ask = Norm("n1", "Pregunta antes de desplegar en producción, aunque el cambio parezca pequeño y las pruebas estén en verde.")
    private val tests = Norm("n2", "Pasa las pruebas antes de dar algo por terminado.")

    private var overview by mutableStateOf(
        NormsOverview(
            groups = listOf(GroupNorms("team:web", listOf(ask, tests)), GroupNorms("team:ops", listOf(Norm("n3", "Avisa de cada parada.")))),
            review = listOf("n1", "n3"), maxNorms = 3, maxLength = 200, staleDays = 90,
        ),
    )
    private var draft by mutableStateOf<NormDraft?>(null)
    private var notice by mutableStateOf<NormNotice?>(null)
    private val changes = mutableListOf<NormChange>()

    private fun show(dark: Boolean = false, content: @Composable () -> Unit) = composeRule.setContent {
        KoineTheme(darkTheme = dark) {
            val groups = listOf(web, ops)
            CompositionLocalProvider(
                LocalNormActions provides NormActions(
                    overview = overview, notice = notice,
                    groupsFor = { NormLogic.groupsFor(it, groups) },
                    onOpen = { draft = it }, onChange = { changes += it }, onDismissNotice = { notice = null },
                ),
            ) {
                content()
                draft?.let { NormEditorDialog(it, groups, cards, onDismiss = { draft = null }) }
            }
        }
    }

    @Composable
    private fun Sheet() = GroupDetailSheet(
        group = web, cards = cards, adminAgents = emptyList(), hostLabels = emptyMap(), mutatingMemberIds = emptySet(),
        isDeleting = false, onAddMember = {}, onRemoveMember = {}, onDeleteGroup = {}, onDismiss = {},
    )

    @Test
    fun aGroupShowsItsNormsWholeAndOneIsChangedKeptOrDeleted() {
        show { Sheet() }
        composeRule.onNodeWithTag("norms_members_without").performScrollTo()
        composeRule.onNodeWithText(ask.text).assertIsDisplayed()
        composeRule.onNodeWithTag("norms_members_without").assertIsDisplayed()
        capture("norms_group_light")
        composeRule.onNodeWithTag("norm_n2").performClick()
        capture("norms_edit_light")
        composeRule.onNodeWithTag("norm_save").performClick()
        composeRule.onNodeWithTag("norm_text").performTextReplacement(ask.text.uppercase())
        composeRule.onNodeWithTag("norm_save").assertIsNotEnabled()
        composeRule.onNodeWithTag("norm_text").performTextReplacement("a".repeat(201))
        composeRule.onNodeWithTag("norm_save").assertIsNotEnabled()
        composeRule.onNodeWithTag("norm_text").performTextReplacement("Pasa las pruebas")
        composeRule.onNodeWithTag("norm_save").performClick()
        composeRule.onNodeWithTag("norm_delete").performScrollTo().performClick()
        assertEquals(
            listOf(NormChange.Keep(listOf(tests)), NormChange.Reword("n2", "Pasa las pruebas"), NormChange.Delete("n2")),
            changes,
        )
    }

    @Test
    fun theUndoIsInSightWithoutScrolling() {
        show(dark = true) { Sheet() }
        composeRule.onNodeWithTag("norms_members_without").performScrollTo()
        val undo = NormChange.Delete("n9")
        composeRule.runOnIdle { notice = NormNotice("Norma guardada", undo) }
        composeRule.onNodeWithTag("norm_undo").assertIsDisplayed()
        capture("norms_undo_dark")
        composeRule.onNodeWithTag("norm_undo").performClick()
        assertEquals(listOf<NormChange>(undo), changes)
    }

    @Test
    fun aFullGroupAsksWhichOneGivesUpItsPlace() {
        overview = overview.copy(maxNorms = 2)
        show { Sheet() }
        composeRule.onNodeWithTag("norm_add").performScrollTo().performClick()
        composeRule.onNodeWithTag("norm_text").performTextReplacement("Escribe claro")
        composeRule.onNodeWithTag("norm_save").assertIsNotEnabled()
        composeRule.onNodeWithTag("norm_replace_n1").performScrollTo().performClick()
        capture("norms_full_light")
        composeRule.onNodeWithTag("norm_save").assertIsEnabled().performClick()
        assertEquals("n1", (changes.single() as NormChange.Add).request.replaces)
    }

    private fun proposals(open: List<Proposal> = emptyList()): @Composable () -> Unit = {
        ProposalsScreen(
            overview = ProposalsOverview(open = open), cards = cards, groups = listOf(web, ops), isLoading = false,
            loadErrorMessage = null, actionErrorMessage = null, decidingIds = emptySet(), onRefresh = {},
            onDismissActionError = {}, onApprove = { _, _, _ -> }, onReject = { _, _, _ -> }, onBack = {},
        )
    }

    @Test
    fun theOldOnesAreReadWholeAndKeptTogether() {
        show(content = proposals())
        composeRule.onNodeWithText(ask.text).assertIsDisplayed()
        composeRule.onNodeWithText("Avisa de cada parada.").assertIsDisplayed()
        capture("norms_review_light")
        composeRule.onNodeWithTag("norms_keep_all").performClick()
        assertEquals(listOf("n1", "n3"), (changes.single() as NormChange.Keep).norms.map { it.id })
    }

    private val proposed = Proposal(
        id = "p1", agent = "team:m-1", state = "open", reason = "Lo has pedido dos veces esta semana", version = "v1",
        items = listOf(
            ProposalItem(kind = "add_norm", group = "web", text = "Escribe los textos en español.", norms = listOf(ask, tests)),
            ProposalItem(
                kind = "remove_norm", group = "web", norm = "n2", norms = listOf(ask, tests),
                before = ProposalSnapshot(norm = tests.text), now = ProposalSnapshot(norm = tests.text),
            ),
        ),
    )

    @Test
    fun aProposalShowsTheNormAndTheOthersOfTheGroup() {
        overview = overview.copy(review = emptyList())
        show(content = proposals(listOf(proposed)))
        composeRule.onNodeWithText("Escribe los textos en español.").assertIsDisplayed()
        // Among the others of both changes.
        composeRule.onAllNodesWithText(ask.text).assertCountEquals(2)
        // Among the others of the new one, and as the one to delete.
        composeRule.onAllNodesWithText(tests.text).assertCountEquals(2)
        capture("norms_proposal_light")
        composeRule.onNodeWithTag("proposal_edit_p1").performScrollTo().performClick()
        composeRule.onNodeWithTag("proposal_edit_approve_btn").assertIsEnabled()
        SystemClock.sleep(600)
        capture("norms_proposal_edit_light")
        composeRule.onNodeWithTag("proposal_edit_text_0").performTextReplacement("a".repeat(201))
        composeRule.onNodeWithTag("proposal_edit_approve_btn").assertIsNotEnabled()
    }

    @Test
    fun theProposalInDark() {
        show(dark = true, content = proposals(listOf(proposed)))
        capture("norms_proposal_dark")
    }

    @Test
    fun aMessageBecomesANormAfterReadingItAndChoosingTheGroup() {
        val message = ChatMessage(
            id = "msg-1", peer = "team:m-1", from = "team:m-1", text = "Desde ahora aviso\nantes de cada parada",
            at = "2027-01-01T08:00:00Z",
        )
        show {
            ChatThreadScreen(
                target = ChatTarget.Agent("team:m-1"), title = "Ann", subtitle = "", isOnline = true, group = null, cards = cards,
                messages = listOf(message), failedMessages = emptyList(), attachmentsEnabled = false, draftText = "",
                pendingAttachments = emptyList(), isLoading = false, isSending = false, errorMessage = null, onBack = {}, onRefresh = {},
                onDraftChange = {}, onPickAttachment = {}, onRemoveAttachment = {}, onSend = {}, onRetryFailed = {}, onDiscardFailed = {},
                onDownloadAttachment = {},
            )
        }
        composeRule.onNodeWithTag("msg_menu_${StarredLogic.messageKey(message)}").performClick()
        composeRule.onNodeWithTag("msg_save_norm").performClick()
        composeRule.onNodeWithTag("norm_group_team:ops").performClick()
        capture("norms_from_message_light")
        assertEquals(emptyList<NormChange>(), changes)
        composeRule.onNodeWithTag("norm_save").performClick()
        val sent = (changes.single() as NormChange.Add).request
        assertEquals(listOf("team:ops", "Desde ahora aviso antes de cada parada", "msg-1", "team:m-1"), listOf(sent.group, sent.text, sent.source, sent.fromAgent))
    }

    private fun capture(name: String) {
        composeRule.waitForIdle()
        instrumentation.waitForIdleSync()
        SystemClock.sleep(300)
        val bitmap: Bitmap = instrumentation.uiAutomation.takeScreenshot() ?: return
        val dir = File(instrumentation.targetContext.getExternalFilesDir(null), "screenshots").apply { mkdirs() }
        FileOutputStream(File(dir, "$name.png")).use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
    }
}
