package dev.koine.android.ui

import android.graphics.Bitmap
import android.os.ParcelFileDescriptor
import android.os.SystemClock
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.unit.Density
import androidx.test.platform.app.InstrumentationRegistry
import dev.koine.android.R
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.AgentConversationSummary
import dev.koine.android.data.model.AskedQuestion
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.model.Proposal
import dev.koine.android.data.model.ProposalItem
import dev.koine.android.data.model.ProposalSnapshot
import dev.koine.android.data.model.ProposalsOverview
import dev.koine.android.data.model.WaitingAlert
import dev.koine.android.data.model.WaitingSession
import dev.koine.android.data.starred.StarredLogic
import dev.koine.android.ui.approvals.ApprovalsScreen
import dev.koine.android.ui.chats.ChatThreadScreen
import dev.koine.android.ui.chats.ChatsListScreen
import dev.koine.android.ui.components.LocalWaitingActions
import dev.koine.android.ui.components.WaitingActions
import dev.koine.android.ui.proposals.ProposalsScreen
import dev.koine.android.ui.theme.KoineTheme
import java.io.File
import java.io.FileOutputStream
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test

/** Stuck agents, messages that wait for an answer, and the notices of a proposal (0.11.0). Invented data. */
class Android0110WaitingAndQuestionsTest {

    @get:Rule
    val composeRule = createComposeRule()

    private val instrumentation get() = InstrumentationRegistry.getInstrumentation()
    private fun str(id: Int) = instrumentation.targetContext.getString(id)

    private val cards = (1..3).associate {
        "team:m-$it" to AgentCard(
            id = "m-$it", namespace = "team", alias = listOf("Ann", "Bob", "Cid")[it - 1], kind = "claude", host = "box-1", online = it != 1,
        )
    }
    private val stopped = WaitingAlert(
        agent = "team:m-1", id = "w1", kind = "stopped", since = "2027-01-01T09:00:00Z",
        session = WaitingSession("team:l-box", "claude-app", "box-1"),
    )
    private val unread = WaitingAlert(agent = "team:m-2", id = "w2", kind = "unread", since = "2027-01-01T09:10:00Z", count = 3)
    private val atRest = WaitingAlert(
        agent = "team:m-3", id = "w3", kind = "unread", since = "2027-01-01T09:20:00Z", count = 2, quiet = true,
    )

    private fun approvals(dark: Boolean, actions: WaitingActions) = composeRule.setContent {
        KoineTheme(darkTheme = dark) {
            CompositionLocalProvider(LocalWaitingActions provides actions) {
                ApprovalsScreen(
                    approvals = emptyList(),
                    cards = cards,
                    hostLabels = mapOf("box-1" to "Workstation"),
                    isLoading = false,
                    decidingIds = emptySet(),
                    errorMessage = null,
                    onRefresh = {},
                    onApprove = {},
                    onDeny = { _, _ -> },
                    onDismissError = {},
                    waitingAlerts = listOf(stopped, unread, atRest),
                    onOpenChat = {},
                    modifier = Modifier.statusBarsPadding(),
                )
            }
        }
    }

    @Test
    fun aStoppedSessionIsClosedOnlyAfterConfirmingAndEachAlertCanBeHidden() {
        val closed = mutableListOf<String>()
        val hidden = mutableListOf<String>()
        var opened = 0
        approvals(
            dark = false,
            WaitingActions(
                onHide = { hidden += it.id },
                onCloseSession = { closed += it.id },
                terminalOf = { w -> if (w.id == "w1") ({ opened++ }) else null },
            ),
        )
        capture("waiting_light")
        composeRule.onNodeWithTag("waiting_terminal_w1").performClick()
        assertEquals(1, opened)
        composeRule.onNodeWithTag("waiting_close_w2").assertDoesNotExist()
        composeRule.onNodeWithTag("waiting_hide_w3").assertDoesNotExist()
        composeRule.onNodeWithTag("waiting_close_w1").performClick()
        capture("waiting_close_light")
        assertEquals(emptyList<String>(), closed)
        composeRule.onNodeWithText(str(R.string.action_cancel)).performClick()
        assertEquals(emptyList<String>(), closed)
        composeRule.onNodeWithTag("waiting_close_w1").performClick()
        composeRule.onNodeWithTag("waiting_close_confirm").performClick()
        assertEquals(listOf("w1"), closed)
        composeRule.onNodeWithTag("waiting_hide_w2").performClick()
        assertEquals(listOf("w2"), hidden)
    }

    @Test
    fun theStuckOnesInDark() {
        approvals(dark = true, WaitingActions(onHide = {}, onCloseSession = {}))
        composeRule.onNodeWithTag("waiting_alert_w3").assertIsDisplayed()
        capture("waiting_dark")
    }

    private fun chats(dark: Boolean, onOpen: (ChatTarget) -> Unit = {}) = composeRule.setContent {
        KoineTheme(darkTheme = dark) {
            ChatsListScreen(
                agentSummaries = listOf(
                    AgentConversationSummary(
                        peer = "team:m-1", lastAt = "2027-01-01T10:00:00Z", lastText = "Sigo con las pruebas", questions = 1,
                        asked = AskedQuestion(
                            "2027-01-01T08:00:00Z", "m-1", "¿Borro la tabla antigua o la dejo una semana más por si hay que volver atrás?",
                        ),
                    ),
                    AgentConversationSummary(peer = "team:m-2", lastAt = "2027-01-01T10:10:00Z", lastText = "Listo"),
                ),
                groupSummaries = emptyList(),
                groups = emptyList(),
                cards = cards,
                hostLabels = emptyMap(),
                isLoading = false,
                onRefresh = {},
                onOpenChat = onOpen,
                modifier = Modifier.statusBarsPadding(),
            )
        }
    }

    @Test
    fun theListPutsTheQuestionOnTopWithItsText() {
        var opened: ChatTarget? = null
        chats(dark = false) { opened = it }
        composeRule.onNodeWithText("Borro la tabla", substring = true).assertIsDisplayed()
        capture("questions_list_light")
        composeRule.onNodeWithText("Borro la tabla", substring = true).performClick()
        assertEquals(ChatTarget.Agent("team:m-1"), opened)
    }

    @Test
    fun theListInDark() {
        chats(dark = true)
        capture("questions_list_dark")
    }

    @Test
    fun aQuestionIsMarkedInItsChatAndCanBePutAway() {
        val question = ChatMessage(
            id = "q1", peer = "team:m-1", from = "team:m-1", text = "¿Borro la tabla antigua?", at = "2027-01-01T08:00:00Z", question = true,
        )
        composeRule.setContent {
            KoineTheme(darkTheme = false) {
                var messages by remember { mutableStateOf(listOf(question)) }
                ChatThreadScreen(
                    target = ChatTarget.Agent("team:m-1"), title = "Ann", subtitle = "", isOnline = true, group = null, cards = cards,
                    messages = messages, failedMessages = emptyList(), attachmentsEnabled = false, draftText = "",
                    pendingAttachments = emptyList(), isLoading = false, isSending = false, errorMessage = null, onBack = {}, onRefresh = {},
                    onDraftChange = {}, onPickAttachment = {}, onRemoveAttachment = {}, onSend = {}, onRetryFailed = {}, onDiscardFailed = {},
                    onDownloadAttachment = {},
                    onPutQuestionAway = { m -> messages = messages.map { if (it.id == m.id) it.copy(question = false) else it } },
                )
            }
        }
        val key = StarredLogic.messageKey(question)
        composeRule.onNodeWithTag("msg_question_$key").assertIsDisplayed()
        composeRule.onNodeWithTag("msg_menu_$key").performClick()
        capture("question_chat_light")
        composeRule.onNodeWithTag("msg_question_away").performClick()
        composeRule.onNodeWithTag("msg_question_$key").assertDoesNotExist()
        composeRule.onNodeWithTag("msg_menu_$key").performClick()
        composeRule.onNodeWithTag("msg_question_away").assertDoesNotExist()
    }

    /** With the keyboard open and large text, both the notice and what is being written are in sight. */
    @Test
    fun theNoticeOfAChangedProposalLeavesRoomForWhatIsWritten() {
        fun overview(version: String) = ProposalsOverview(
            open = listOf(
                Proposal(
                    id = "p1", agent = "team:m-1", state = "open", reason = "Repartir mejor el trabajo", version = version,
                    items = listOf(
                        ProposalItem(
                            kind = "set_role", agent = "m-2", role = "Revisa los cambios del servidor y los publica. ".repeat(6).trim(),
                            now = ProposalSnapshot(role = "Publica"),
                        ),
                    ),
                ),
            ),
        )
        var current by mutableStateOf(overview("v1"))
        composeRule.setContent {
            val density = LocalDensity.current
            CompositionLocalProvider(LocalDensity provides Density(density.density, 1.5f)) {
                KoineTheme(darkTheme = false) {
                    ProposalsScreen(
                        overview = current, cards = cards, groups = emptyList(), isLoading = false, loadErrorMessage = null,
                        actionErrorMessage = null, decidingIds = emptySet(), onRefresh = {}, onDismissActionError = {},
                        onApprove = { _, _, _ -> }, onReject = { _, _, _ -> }, onBack = {},
                    )
                }
            }
        }
        composeRule.onNodeWithTag("proposal_edit_p1").performClick()
        composeRule.onNodeWithTag("proposal_edit_text_0").performClick()
        val end = SystemClock.uptimeMillis() + 8_000
        while (!shell("dumpsys input_method").contains("mInputShown=true") && SystemClock.uptimeMillis() < end) SystemClock.sleep(200)
        assertTrue("the keyboard is open", shell("dumpsys input_method").contains("mInputShown=true"))
        composeRule.onNode(hasSetTextAction()).performTextInput("Y avisa. ")
        capture("proposal_keyboard_before")
        composeRule.runOnIdle { current = overview("v2") }
        composeRule.waitForIdle()
        SystemClock.sleep(600)
        capture("proposal_keyboard_notice")
        composeRule.onNodeWithTag("proposal_edit_version_banner").assertIsDisplayed()
        composeRule.onNodeWithText(str(R.string.proposals_edit_review_current)).assertIsDisplayed()
        composeRule.onNodeWithTag("proposal_edit_text_0").assertIsDisplayed()
        composeRule.onNodeWithTag("proposal_edit_approve_btn").assertIsNotEnabled()
    }

    private fun shell(command: String): String =
        ParcelFileDescriptor.AutoCloseInputStream(instrumentation.uiAutomation.executeShellCommand(command))
            .bufferedReader().use { it.readText() }

    private fun capture(name: String) {
        composeRule.waitForIdle()
        instrumentation.waitForIdleSync()
        SystemClock.sleep(300)
        val bitmap: Bitmap = instrumentation.uiAutomation.takeScreenshot() ?: return
        val dir = File(instrumentation.targetContext.getExternalFilesDir(null), "screenshots").apply { mkdirs() }
        FileOutputStream(File(dir, "$name.png")).use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
    }
}
