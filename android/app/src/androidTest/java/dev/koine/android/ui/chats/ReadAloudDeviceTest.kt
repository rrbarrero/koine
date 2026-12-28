package dev.koine.android.ui.chats

import android.app.NotificationManager
import android.graphics.Bitmap
import android.os.SystemClock
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithContentDescription
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.performClick
import androidx.test.platform.app.InstrumentationRegistry
import dev.koine.android.R
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.ui.AppViewModel
import dev.koine.android.ui.speech.ReadAloud
import dev.koine.android.ui.theme.KoineTheme
import java.io.File
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test

class ReadAloudDeviceTest {
    @get:Rule val compose = createComposeRule()
    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val app = instrumentation.targetContext.applicationContext as dev.koine.android.KoineApplication
    private val manager = app.getSystemService(NotificationManager::class.java)
    private val play = app.getString(R.string.speech_play)
    private val stop = app.getString(R.string.speech_stop)

    private fun capture(name: String) {
        compose.waitForIdle()
        SystemClock.sleep(300)
        val image = instrumentation.uiAutomation.takeScreenshot()
        val dir = app.getExternalFilesDir("screenshots")!!
        File(dir, "$name.png").outputStream().use { image.compress(Bitmap.CompressFormat.PNG, 100, it) }
        image.recycle()
    }

    private fun notification() = manager.activeNotifications.firstOrNull {
        it.notification.channelId == "koine_read_aloud"
    }?.notification

    @Test
    fun playSwitchStopLockAndLogout() {
        val messages = listOf(
            ChatMessage("one", "default:alpha", text = "The report is ready.", at = "2026-12-28T15:22:00Z"),
            ChatMessage("two", "default:alpha", text = "The next step is to review the documentation. " +
                "The tests are complete and the new version is available for review. " +
                "Please check that the latest changes work on your phone.", at = "2026-12-28T15:24:00Z"),
            ChatMessage("sent", direction = "sent", text = "Thank you!", at = "2026-12-28T15:25:00Z"),
        )
        compose.setContent {
            KoineTheme(darkTheme = false) {
                ChatThreadScreen(
                    target = ChatTarget.Agent("default:alpha"), title = "Alpha", subtitle = "Online",
                    isOnline = true, group = null, cards = emptyMap(), messages = messages,
                    failedMessages = emptyList(), attachmentsEnabled = false, draftText = "",
                    pendingAttachments = emptyList(), isLoading = false, isSending = false,
                    errorMessage = null, onBack = {}, onRefresh = {}, onDraftChange = {},
                    onPickAttachment = {}, onRemoveAttachment = {}, onSend = {},
                    onRetryFailed = {}, onDiscardFailed = {}, onDownloadAttachment = {},
                )
            }
        }
        try {
            val buttons = compose.onAllNodesWithContentDescription(play)
            assertEquals(2, buttons.fetchSemanticsNodes().size)
            capture("idle")
            buttons[1].performClick()
            compose.waitUntil(5000) { notification() != null || ReadAloud.notice.value != null }
            SystemClock.sleep(1000)
            assertNull("Offline speech engine unavailable", ReadAloud.notice.value)
            assertEquals("two", ReadAloud.current.value?.id)
            assertNotNull(notification()?.contentIntent)
            capture("reading")
            compose.onNodeWithContentDescription(play).performClick()
            assertEquals("one", ReadAloud.current.value?.id)
            compose.onNodeWithContentDescription(stop).performClick()
            compose.waitUntil(5000) { notification() == null }
            repeat(3) {
                buttons[0].performClick()
                compose.onNodeWithContentDescription(stop).performClick()
                compose.waitUntil(5000) { notification() == null }
            }
            compose.runOnIdle {
                ReadAloud.play(app, messages.first())
                ReadAloud.stop()
            }
            buttons[1].performClick()
            compose.waitUntil(5000) { notification() != null }
            val automation = instrumentation.uiAutomation
            automation.executeShellCommand("input keyevent 26").close()
            SystemClock.sleep(1200)
            assertEquals("two", ReadAloud.current.value?.id)
            assertNotNull(notification())
            automation.executeShellCommand("input keyevent 26").close()
            automation.executeShellCommand("input keyevent 82").close()
            compose.runOnIdle { AppViewModel(app).logout() }
            compose.waitUntil(5000) { notification() == null }
            assertNull(ReadAloud.current.value)
        } finally {
            ReadAloud.stop()
        }
    }
}
