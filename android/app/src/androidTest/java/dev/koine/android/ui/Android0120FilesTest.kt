package dev.koine.android.ui

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import dev.koine.android.data.files.BusFile
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.LauncherInfo
import dev.koine.android.data.model.LauncherSession
import dev.koine.android.ui.agents.SessionsScreen
import dev.koine.android.ui.files.DeleteFilesDialog
import dev.koine.android.ui.files.FilesActions
import dev.koine.android.ui.files.FilesScreen
import dev.koine.android.ui.files.FilesState
import dev.koine.android.ui.terminal.TerminalScreen
import dev.koine.android.ui.theme.KoineTheme
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test

/** The files of the bus and the terminal inside the app (0.12.0). Invented data. */
class Android0120FilesTest {

    @get:Rule
    val composeRule = createComposeRule()

    private val cards = listOf("m-1" to "Ann", "m-2" to "Bob").associate { (id, alias) ->
        "team:$id" to AgentCard(id = id, namespace = "team", alias = alias, kind = "claude", online = true)
    }
    private val work = file("informe.md", "m-1", "m-2", inTask = true)
    private val photo = file("captura.png", "operator", "m-1")
    private val other = file("datos.csv", "m-2", "operator")

    private fun file(name: String, from: String, to: String, inTask: Boolean = false) = BusFile(
        key = "koine/team/$from/$name", name = name, namespace = "team", from = from, to = to, size = 2048,
        sentAt = "2027-01-01T10:00:00Z", expiresAt = "2027-01-08T10:00:00Z", inTask = inTask,
    )

    @Test
    fun theFilesOfOneAgentAreAskedAboutBeforeTheyAreDeleted() {
        var state by mutableStateOf(FilesState(open = true, files = listOf(work, photo, other)))
        val deleted = mutableListOf<BusFile>()
        composeRule.setContent {
            KoineTheme {
                FilesScreen(state, cards, FilesActions(onAgent = { state = state.copy(agent = it) }, onAsk = { state = state.copy(asking = it) }))
                DeleteFilesDialog(state.asking, onDelete = { deleted += state.asking }, onCancel = { state = state.copy(asking = emptyList()) })
            }
        }
        composeRule.onNodeWithTag("files_agent").performClick()
        composeRule.onNodeWithText("Ann").performClick()
        composeRule.onAllNodesWithText(other.name).assertCountEquals(0)
        composeRule.onNodeWithTag("files_delete_all").performClick()
        assertEquals(emptyList<BusFile>(), deleted)
        composeRule.onNodeWithText("• ${work.name}").assertIsDisplayed()
        composeRule.onNodeWithTag("files_confirm").performClick()
        assertEquals(listOf(work, photo), deleted)
    }

    @Test
    fun aSessionOpensItsTerminalOnlyIfItsLauncherShowsThem() {
        var terminal by mutableStateOf<String?>("control")
        val opened = mutableListOf<String>()
        composeRule.setContent {
            KoineTheme {
                SessionsScreen(
                    launchers = listOf(
                        LauncherInfo(
                            id = "l1", host = "laptop", terminal = terminal,
                            sessions = listOf(LauncherSession(name = "koine-claude-web-1", client = "claude", project = "/srv/work/web")),
                        ),
                    ),
                    hostLabels = emptyMap(), isLoading = false, isSubmitting = false, errorMessage = null, openStatus = null,
                    onBack = {}, onRefresh = {}, onStartSession = { _, _, _, _ -> }, onOpenChat = {}, onDismissStatus = {},
                    onOpenTerminal = { launcher, session -> opened += "$launcher/$session" },
                )
            }
        }
        composeRule.onNodeWithTag("session_terminal_koine-claude-web-1").performClick()
        assertEquals(listOf("l1/koine-claude-web-1"), opened)
        terminal = null
        composeRule.onNodeWithTag("session_terminal_koine-claude-web-1").assertDoesNotExist()
    }

    @Test
    fun aTerminalThatCannotBeOpenedOffersTheBrowserAndTheWayBack() {
        // Nothing listens there.
        val url = "https://localhost:9/#/terminal/l1/koine-claude-web-1"
        val outside = mutableListOf<String>()
        var closed = 0
        composeRule.setContent {
            KoineTheme { TerminalScreen(url, "none", onClose = { closed++ }, onUnauthorized = {}, onOpenOutside = { outside += it }) }
        }
        composeRule.waitUntil(30_000) { composeRule.onAllNodesWithText(back).fetchSemanticsNodes().isNotEmpty() }
        composeRule.onNodeWithTag("terminal_outside").performClick()
        composeRule.onNodeWithText(back).performClick()
        assertEquals(listOf(url), outside)
        assertEquals(1, closed)
    }

    private val back: String
        get() = androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().targetContext.getString(dev.koine.android.R.string.action_back)
}
