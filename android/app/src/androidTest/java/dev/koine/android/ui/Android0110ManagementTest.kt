package dev.koine.android.ui

import android.graphics.Bitmap
import android.os.SystemClock
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.test.platform.app.InstrumentationRegistry
import dev.koine.android.R
import dev.koine.android.data.approvals.ApprovalPolicy
import dev.koine.android.data.approvals.UnseenRequests
import dev.koine.android.data.model.AdminAgentRecord
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.ui.approvals.ApprovalsScreen
import dev.koine.android.ui.approvals.LocalManagementActions
import dev.koine.android.ui.approvals.ManagementActions
import dev.koine.android.ui.approvals.ManagementState
import dev.koine.android.ui.chats.AgentDetailSheet
import dev.koine.android.ui.theme.KoineTheme
import java.io.File
import java.io.FileOutputStream
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test

/** Turning an agent's approvals on and off (0.11.0). Invented data. */
class Android0110ManagementTest {

    @get:Rule
    val composeRule = createComposeRule()

    private val instrumentation get() = InstrumentationRegistry.getInstrumentation()
    private val resources get() = instrumentation.targetContext.resources
    private val agent = "team:m-1"
    private val calls = mutableListOf<String>()
    private var card by mutableStateOf(AgentCard(id = "m-1", namespace = "team", alias = "Ann", kind = "claude", online = true, approvals = listOf("claude")))
    private var state by mutableStateOf(ManagementState(agent, ApprovalPolicy()))
    private var approvals by mutableStateOf(emptyList<ApprovalItem>())

    private fun show(dark: Boolean = false) = composeRule.setContent {
        KoineTheme(darkTheme = dark) {
            CompositionLocalProvider(
                LocalManagementActions provides ManagementActions(state, approvals, onSet = { a, on -> calls += "$a $on" }),
            ) {
                AgentDetailSheet(
                    agentIdentity = agent, card = card, cards = mapOf(agent to card), adminAgents = listOf(AdminAgentRecord(id = agent)),
                    hostLabels = emptyMap(), groups = emptyList(), role = null, waitingAlerts = emptyList(), launchers = emptyList(),
                    onOpenConsole = {}, onDismiss = {},
                )
            }
        }
    }

    private val toggle get() = composeRule.onNodeWithTag("management_switch")

    @Test
    fun itMovesOnlyOnceKoinedHasConfirmedIt() {
        show()
        capture("management_off_light")
        toggle.assertIsOff().performClick()
        assertEquals(listOf("$agent true"), calls)
        toggle.assertIsOff()
        composeRule.runOnIdle { state = state.copy(saving = true) }
        toggle.assertIsOff().assertIsNotEnabled()
        composeRule.runOnIdle { state = ManagementState(agent, ApprovalPolicy(managed = true)) }
        toggle.assertIsOn()
        capture("management_on_light")
        composeRule.runOnIdle { state = ManagementState(agent, error = "Sin conexión") }
        toggle.assertIsNotEnabled()
        composeRule.onNodeWithText("Sin conexión").assertIsDisplayed()
    }

    @Test
    fun whatIsLostIsSaidBefore() {
        state = ManagementState(agent, ApprovalPolicy(managed = true, conversations = mapOf("c-1" to false, "c-2" to true)))
        approvals = listOf(ApprovalItem(id = "a1", agent = agent, expiresAt = "2027-01-01T12:00:00Z"), ApprovalItem(id = "a2", agent = "team:m-2", expiresAt = "2027-01-01T12:00:00Z"))
        show(dark = true)
        toggle.performClick()
        composeRule.onNodeWithText(resources.getQuantityString(R.plurals.management_pending, 1, 1)).assertIsDisplayed()
        composeRule.onNodeWithText(resources.getQuantityString(R.plurals.management_own_lost, 2, 2)).assertIsDisplayed()
        capture("management_ask_dark")
        assertEquals(emptyList<String>(), calls)
        composeRule.onNodeWithTag("management_confirm").performClick()
        assertEquals(listOf("$agent false"), calls)
    }

    @Test
    fun aClaudeWithoutTheHookSaysWhatToRun() {
        card = card.copy(approvals = emptyList())
        show()
        toggle.assertIsOff().assertIsNotEnabled()
        composeRule.onNodeWithText("koine configure claude --approvals-hook").assertIsDisplayed()
        capture("management_missing_light")
    }

    @Test
    fun whatDoesNotArriveLeadsToTheSwitch() {
        composeRule.setContent {
            KoineTheme(darkTheme = false) {
                CompositionLocalProvider(
                    LocalManagementActions provides ManagementActions(
                        unseen = listOf(UnseenRequests(agent, 3, "2027-01-01T08:00:00Z", "2027-01-01T09:00:00Z")),
                        onOpen = { calls += "open $it" }, onLeaveUnseen = { calls += "leave $it" },
                    ),
                ) {
                    ApprovalsScreen(
                        approvals = emptyList(), cards = mapOf(agent to card), hostLabels = emptyMap(), isLoading = false, decidingIds = emptySet(),
                        errorMessage = null, onRefresh = {}, onApprove = {}, onDeny = { _, _ -> }, onDismissError = {},
                    )
                }
            }
        }
        composeRule.onNodeWithTag("unseen_$agent").assertIsDisplayed()
        capture("management_unseen_light")
        composeRule.onNodeWithTag("unseen_open_$agent").performClick()
        composeRule.onNodeWithText(resources.getString(R.string.unseen_leave)).performClick()
        assertEquals(listOf("open $agent", "leave $agent"), calls)
    }

    private fun capture(name: String) {
        composeRule.waitForIdle()
        SystemClock.sleep(500)
        val bitmap = instrumentation.uiAutomation.takeScreenshot() ?: return
        val dir = File(instrumentation.targetContext.getExternalFilesDir(null), "shots").apply { mkdirs() }
        FileOutputStream(File(dir, "$name.png")).use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
    }
}
