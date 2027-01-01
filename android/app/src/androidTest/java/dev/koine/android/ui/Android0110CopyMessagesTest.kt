package dev.koine.android.ui

import android.content.ClipboardManager
import android.content.Context
import android.graphics.Bitmap
import android.os.SystemClock
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.UriHandler
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.click
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.longClick
import androidx.compose.ui.test.onFirst
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTouchInput
import androidx.test.platform.app.InstrumentationRegistry
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.starred.StarredLogic
import dev.koine.android.ui.chats.ChatThreadScreen
import dev.koine.android.ui.chats.StarredMessagesScreen
import dev.koine.android.ui.theme.KoineTheme
import java.io.File
import java.io.FileOutputStream
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test

/** Copying the text of the messages (0.11.0). All data is invented. */
class Android0110CopyMessagesTest {

    @get:Rule
    val composeRule = createComposeRule()

    private val instrumentation get() = InstrumentationRegistry.getInstrumentation()

    private val written = """
        ## Resultado

        Todo **bien**. Mira [la guía](https://example.com/guia).

        | Prueba | Estado |
        |---|---|
        | lint | ok |

        ```sh
        cargo test --workspace
        ```
    """.trimIndent()

    private val received = ChatMessage(
        id = "r1", peer = "team:m-ann", from = "team:m-ann", text = written, at = "2027-01-01T10:00:00Z",
    )
    private val sent = ChatMessage(
        id = "s1", peer = "team:m-ann", direction = "sent", text = "Prueba `make check`", at = "2027-01-01T10:01:00Z",
    )
    private val cards = mapOf(
        "team:m-ann" to AgentCard(id = "m-ann", namespace = "team", alias = "Ann", kind = "claude", online = true),
    )

    private fun clip(): String? {
        var text: String? = null
        instrumentation.runOnMainSync {
            val manager = instrumentation.targetContext.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
            text = manager.primaryClip?.getItemAt(0)?.text?.toString()
        }
        return text
    }

    private fun tag(prefix: String, m: ChatMessage) = "${prefix}_${StarredLogic.messageKey(m)}"

    private val opened = mutableListOf<String>()

    private fun chat(messages: List<ChatMessage> = listOf(received, sent)) = composeRule.setContent {
        val links = object : UriHandler {
            override fun openUri(uri: String) { opened += uri }
        }
        CompositionLocalProvider(LocalUriHandler provides links) { KoineTheme(darkTheme = false) {
            ChatThreadScreen(
                target = ChatTarget.Agent("team:m-ann"),
                title = "Ann",
                subtitle = "",
                isOnline = true,
                group = null,
                cards = cards,
                messages = messages,
                failedMessages = emptyList(),
                attachmentsEnabled = false,
                draftText = "",
                pendingAttachments = emptyList(),
                isLoading = false,
                isSending = false,
                errorMessage = null,
                onBack = {},
                onRefresh = {},
                onDraftChange = {},
                onPickAttachment = {},
                onRemoveAttachment = {},
                onSend = {},
                onRetryFailed = {},
                onDiscardFailed = {},
                onDownloadAttachment = {},
                onOpenGroupDetail = {},
            )
        } }
    }

    @Test
    fun aLongPressOnALinkOpensTheMenuAndATapStillOpensTheLink() {
        val link = sent.copy(text = "https://example.com/una/ruta/larga")
        chat(listOf(link))
        val onLink = Offset(160f, 60f)
        composeRule.onNodeWithTag(tag("msg_bubble", link)).performTouchInput { longClick(onLink) }
        composeRule.onNodeWithTag("msg_copy").performClick()
        composeRule.waitForIdle()
        assertEquals(link.text, clip())
        assertEquals(emptyList<String>(), opened)
        composeRule.onNodeWithTag(tag("msg_bubble", link)).performTouchInput { click(onLink) }
        composeRule.waitForIdle()
        assertEquals(listOf(link.text), opened)
    }

    @Test
    fun aMessageIsCopiedAsItWasWrittenFromItsMenuAndFromALongPress() {
        chat()
        composeRule.onNodeWithTag(tag("msg_menu", received)).performClick()
        capture("copy_menu_light")
        composeRule.onNodeWithTag("msg_copy").performClick()
        composeRule.waitForIdle()
        assertEquals(written, clip())

        composeRule.onNodeWithTag(tag("msg_bubble", sent)).performTouchInput { longClick(Offset(40f, 40f)) }
        composeRule.onNodeWithTag("msg_copy").performClick()
        composeRule.waitForIdle()
        assertEquals("Prueba `make check`", clip())
        composeRule.onNodeWithTag("msg_copy").assertDoesNotExist()
    }

    @Test
    fun theCopyButtonOfTheCodeStillCopiesOnlyTheCode() {
        chat()
        val label = instrumentation.targetContext.getString(dev.koine.android.R.string.approvals_copy_cd)
        composeRule.onAllNodes(hasContentDescription(label)).onFirst().performClick()
        composeRule.waitForIdle()
        assertEquals("cargo test --workspace", clip())
    }

    @Test
    fun aPartIsTakenFromTheWholeScreenText() {
        chat()
        composeRule.onNodeWithTag(tag("msg_menu", received)).performClick()
        composeRule.onNodeWithTag("msg_select").performClick()
        composeRule.onNodeWithTag("msg_select_text").assertIsDisplayed()
            .performTouchInput { longClick(Offset(120f, 30f)) }
        capture("select_text_light")
    }

    @Test
    fun talkBackOffersTheActionsByName() {
        chat()
        val nodes = composeRule.onAllNodes(
            androidx.compose.ui.test.SemanticsMatcher.keyIsDefined(SemanticsActions.CustomActions),
        ).fetchSemanticsNodes()
        val copy = instrumentation.targetContext.getString(dev.koine.android.R.string.message_copy)
        val actions = nodes.flatMap { it.config[SemanticsActions.CustomActions] }.filter { it.label == copy }
        assertEquals("one for each message", 2, actions.size)
        composeRule.runOnUiThread { assertTrue(actions.first().action()) }
        composeRule.waitForIdle()
        assertEquals(written, clip())
    }

    @Test
    fun aStarredMessageCutInTheListIsCopiedWholeOrNotAtAll() {
        val cut = received.copy(text = "## Resultado", truncated = true, starredAt = "2027-01-01T10:02:00Z")
        var whole: String? = null
        composeRule.setContent {
            KoineTheme(darkTheme = true) {
                StarredMessagesScreen(
                    messages = listOf(cut),
                    limit = 500,
                    filterChat = null,
                    cards = cards,
                    groups = emptyList(),
                    isLoading = false,
                    errorMessage = null,
                    onSelectFilter = {},
                    onOpenMessage = {},
                    onUnstarMessage = {},
                    onRefresh = {},
                    onBack = {},
                    onWholeText = { whole },
                )
            }
        }
        instrumentation.runOnMainSync {
            (instrumentation.targetContext.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager).clearPrimaryClip()
        }
        composeRule.onNodeWithTag(tag("starred_card", cut)).performTouchInput { longClick() }
        capture("starred_menu_dark")
        composeRule.onNodeWithTag("msg_copy").performClick()
        composeRule.waitForIdle()
        assertNull("its beginning alone is never copied", clip())

        whole = written
        composeRule.onNodeWithTag(tag("starred_menu", cut)).performClick()
        composeRule.onNodeWithTag("msg_copy").performClick()
        composeRule.waitForIdle()
        assertEquals(written, clip())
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
