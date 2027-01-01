package dev.koine.android.ui

import android.graphics.Bitmap
import androidx.compose.foundation.layout.Column
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.hasTestTag
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollToIndex
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performScrollToNode
import androidx.test.platform.app.InstrumentationRegistry
import dev.koine.android.R
import dev.koine.android.data.launch.FrequentSessions
import dev.koine.android.data.launch.FrequentSpot
import dev.koine.android.data.launch.SessionPrefill
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.LauncherInfo
import dev.koine.android.data.model.LauncherSession
import dev.koine.android.data.record.RecordLogic
import dev.koine.android.data.record.RecordReader
import dev.koine.android.data.record.RecordRow
import dev.koine.android.data.record.RecordedRequest
import dev.koine.android.data.record.RequestRecord
import dev.koine.android.data.record.RequestTime
import dev.koine.android.ui.agents.AgentsScreen
import dev.koine.android.ui.agents.SessionsScreen
import dev.koine.android.ui.frequent.FrequentActions
import dev.koine.android.ui.frequent.FrequentNotice
import dev.koine.android.ui.frequent.FrequentNoticeBar
import dev.koine.android.ui.frequent.FrequentState
import dev.koine.android.ui.frequent.LocalFrequentActions
import dev.koine.android.ui.record.RecordActions
import dev.koine.android.ui.record.RecordNotice
import dev.koine.android.ui.record.RecordScreen
import dev.koine.android.ui.record.RecordSend
import dev.koine.android.ui.record.RecordState
import dev.koine.android.ui.theme.KoineTheme
import java.io.File
import java.io.FileOutputStream
import java.time.Instant
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test

/** The sessions opened most, and the record of requests (0.11.0). Invented data. */
class Android0110SessionsRecordTest {

    @get:Rule
    val composeRule = createComposeRule()

    private val instrumentation get() = InstrumentationRegistry.getInstrumentation()
    private fun text(id: Int, vararg args: Any) = instrumentation.targetContext.getString(id, *args)

    private val calls = mutableListOf<String>()
    private fun spot(n: Int, online: Boolean = true, pinned: Boolean = false) = FrequentSpot(
        launcher = "team:l-box", host = "box", client = if (n % 2 == 0) "codex" else "claude", project = "/home/ann/work/proyecto-$n",
        name = "agente-$n", agent = "team:m-$n", online = online, pinned = pinned,
    )
    private val open = spot(1, pinned = true).run {
        copy(session = LauncherSession("s1", client, project, Instant.now().minusSeconds(7_300).toString()))
    }
    private var state by mutableStateOf(
        FrequentState(
            sessions = FrequentSessions(listOf(open, spot(2), spot(3, online = false), spot(4), spot(5), spot(6)), since = "2026-12-28T08:00:00Z"),
            busy = setOf(spot(4).key), opening = setOf(spot(4).key),
            notice = FrequentNotice("Abriendo Codex en proyecto-4 en Torre…", closes = spot(4).key, lasting = true),
        ),
    )

    @Composable
    private fun Agents() = CompositionLocalProvider(
        LocalFrequentActions provides FrequentActions(
            state = state,
            onTap = { calls += "tap ${it.name}" }, onFirstMessage = { calls += "first ${it.name}" },
            onPin = { s, on -> calls += "pin ${s.name} $on" }, onRemove = { calls += "remove ${it.name}" },
            onClose = { calls += "close $it" },
        ),
    ) {
        Column {
            AgentsScreen(
                cards = emptyMap(), adminAgents = emptyList(), hostLabels = mapOf("box" to "Torre del despacho"), approvals = emptyList(),
                onRefresh = {}, onOpenChat = {}, onOpenApprovals = {}, modifier = androidx.compose.ui.Modifier.weight(1f),
            )
            FrequentNoticeBar()
        }
    }

    @Test
    fun aSpotIsOpenedOnceAndCanBePinnedRemovedOrClosed() {
        composeRule.setContent { KoineTheme(darkTheme = false) { Agents() } }
        capture("frequent_light")
        composeRule.onNodeWithText(text(R.string.frequent_state_open_hours, 2)).assertIsDisplayed()
        composeRule.onNodeWithTag("frequent_${spot(5).key}").assertDoesNotExist()
        composeRule.onNodeWithTag("frequent_${spot(4).key}").assertIsNotEnabled()
        composeRule.onNodeWithTag("frequent_${spot(2).key}").performClick()
        composeRule.onNodeWithTag("frequent_${spot(3).key}").performClick()
        composeRule.onNodeWithTag("frequent_close").performClick()
        composeRule.onNodeWithTag("frequent_menu_${open.key}").performClick()
        composeRule.onNodeWithText(text(R.string.frequent_unpin)).performClick()
        composeRule.onNodeWithTag("frequent_menu_${spot(3).key}").performClick()
        composeRule.onNodeWithText(text(R.string.frequent_first_message)).assertDoesNotExist()
        composeRule.onNodeWithText(text(R.string.frequent_remove)).performClick()
        composeRule.onNodeWithTag("frequent_more").performClick()
        composeRule.onNodeWithTag("frequent_${spot(6).key}").assertExists()
        assertEquals(
            listOf("tap agente-2", "tap agente-3", "close ${spot(4).key}", "pin agente-1 false", "remove agente-3"), calls,
        )
    }

    @Test
    fun anOlderKoinedShowsNoSection() {
        state = FrequentState()
        composeRule.setContent { KoineTheme(darkTheme = true) { Agents() } }
        composeRule.onNodeWithTag("frequent").assertDoesNotExist()
        composeRule.runOnIdle { state = FrequentState(sessions = FrequentSessions(counting = true)) }
        composeRule.onNodeWithText(text(R.string.frequent_counting)).assertIsDisplayed()
    }

    @Test
    fun theFormKeepsWhatItCameWithWhileTheLaunchersArrive() {
        var launchers by mutableStateOf(emptyList<LauncherInfo>())
        composeRule.setContent {
            KoineTheme(darkTheme = false) {
                SessionsScreen(
                    launchers = launchers, hostLabels = emptyMap(), isLoading = false, isSubmitting = false, errorMessage = null,
                    openStatus = null, onBack = {}, onRefresh = {}, onOpenChat = {}, onDismissStatus = {},
                    onStartSession = { l, c, p, m -> calls += "$l $c $p $m" },
                    prefill = SessionPrefill("team:l-z", "codex", "/w/web"),
                )
            }
        }
        composeRule.waitForIdle()
        composeRule.runOnIdle {
            launchers = listOf(
                LauncherInfo(id = "team:l-a", host = "a", clients = listOf("claude"), projects = listOf("/w/api")),
                LauncherInfo(id = "team:l-z", host = "z", clients = listOf("claude", "codex"), projects = listOf("/w/api")),
            )
        }
        composeRule.waitForIdle()
        composeRule.onNodeWithText(text(R.string.sessions_open_button)).performClick()
        assertEquals(listOf("team:l-z codex /w/web null"), calls)
    }

    private val cards = (1..3).associate {
        "team:m-$it" to AgentCard(id = "m-$it", namespace = "team", alias = listOf("Ann", "Bob", "Cleo")[it - 1], kind = "codex", online = it != 2)
    }

    private fun row(n: Int, times: Int, outcome: String = "approved", command: String = "cargo test -p modulo-$n --all-features -- --nocapture") =
        RecordRow(
            RecordedRequest(
                id = "r$n", agent = "team:m-${n % 2 + 1}", at = "2027-01-01T09:${"%02d".format(n % 60)}:00Z", client = "codex", host = "box",
                cwd = "~/work/web", tool = "Bash", command = command, why = "no_rule", outcome = outcome,
            ),
            List(times) { RequestTime(id = "r$n-$it", at = "2027-01-01T09:00:00Z", outcome = outcome, notRun = true) },
        )

    private var record by mutableStateOf(
        RecordState(
            open = true,
            record = RequestRecord(
                keep = "full", mark = 9, now = "2027-01-01T10:00:00Z", moreRows = 12,
                rows = listOf(row(1, 6), row(2, 1, "denied"), row(3, 1, "waiting", "rm -rf build"), row(4, 2, "expired", "cat <<EOF > a.txt\nuno\ndos\nEOF")),
            ),
            readers = listOf(RecordReader("team:m-3", "2027-01-01T08:00:00Z")),
            notice = RecordNotice("Hecho: no sale hasta que se vuelva a pedir.", undo = "cc-1"),
        ),
    )

    private fun showRecord(dark: Boolean = false) = composeRule.setContent {
        KoineTheme(darkTheme = dark) {
            RecordScreen(
                record, cards, mapOf("box" to "Torre"),
                RecordActions(
                    onClear = { calls += "clear" }, onDone = { calls += "done ${it.first.id}" }, onUndo = { calls += "undo $it" },
                    onPrepareSend = { rows, one ->
                        calls += "prepare ${rows.size} $one"
                        record = record.copy(send = RecordSend(rows, one, RecordLogic.message(rows, one)))
                    },
                    onSend = { to, _ -> calls += "send $to" },
                ),
            )
        }
    }

    @Test
    fun theRecordIsClearedUndoneAndSent() {
        showRecord()
        capture("record_light")
        composeRule.onNodeWithTag("record_done_r3").assertDoesNotExist()
        // Who can read it is above the list, whatever its length.
        composeRule.onNodeWithText(text(R.string.record_reader_remove)).assertIsDisplayed()
        composeRule.onNodeWithTag("record_done_r1").performScrollTo().performClick()
        composeRule.onNodeWithTag("record_undo").performClick()
        composeRule.onNodeWithTag("record_list").performScrollToIndex(0)
        composeRule.onNodeWithTag("record_clear").performClick()
        composeRule.onNodeWithTag("record_send").performClick()
        capture("record_send_light")
        composeRule.onNodeWithTag("record_to_team:m-3").performClick()
        composeRule.onNodeWithTag("record_send_confirm").performClick()
        assertEquals(listOf("done r1", "undo cc-1", "clear", "prepare 4 false", "send team:m-3"), calls)
    }

    @Test
    fun aRowOpensWholeAndOnlyThat() {
        showRecord(dark = true)
        composeRule.onNodeWithTag("record_list").performScrollToNode(hasTestTag("record_r4"))
        composeRule.onNodeWithText("cat <<EOF > a.txt uno dos EOF").performClick()
        composeRule.onNodeWithText("cat <<EOF > a.txt\nuno\ndos\nEOF").assertExists()
        capture("record_open_dark")
    }

    @Test
    fun twoThousandCommandsCanStillBeClearedAndSent() {
        record = record.copy(record = record.record!!.copy(rows = (1..2_000).map { row(it, 5, command = "echo $it " + "x".repeat(8_000)) }))
        showRecord()
        composeRule.onNodeWithTag("record_clear").performClick()
        composeRule.onNodeWithTag("record_send").performClick()
        composeRule.onNodeWithTag("record_send_confirm").assertIsDisplayed()
        assertEquals(listOf("clear", "prepare 2000 false"), calls)
    }

    private fun capture(name: String) {
        composeRule.waitForIdle()
        android.os.SystemClock.sleep(400)
        val bitmap = instrumentation.uiAutomation.takeScreenshot() ?: composeRule.onRoot().captureToImage().asAndroidBitmap()
        val dir = File(instrumentation.targetContext.getExternalFilesDir(null), "shots").apply { mkdirs() }
        FileOutputStream(File(dir, "$name.png")).use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
    }
}
