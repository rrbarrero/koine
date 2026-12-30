package dev.koine.android.ui

import android.content.res.Configuration
import android.graphics.Bitmap
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollToIndex
import androidx.compose.ui.unit.Density
import androidx.test.platform.app.InstrumentationRegistry
import dev.koine.android.R
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.data.model.MessageAttachment
import dev.koine.android.data.model.StarChangeEvent
import dev.koine.android.data.starred.StarredLogic
import dev.koine.android.ui.chats.ChatThreadScreen
import dev.koine.android.ui.chats.StarredMessagesScreen
import dev.koine.android.ui.theme.KoineTheme
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import java.io.File
import java.io.FileOutputStream
import java.time.Instant
import java.util.Locale

class Android070StarredTest {

    @get:Rule
    val composeRule = createComposeRule()

    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val now = Instant.now()

    private val sampleCards = mapOf(
        "default:mac-claude" to AgentCard(
            id = "mac-claude",
            namespace = "default",
            kind = "claude",
            host = "macbook",
            alias = "reef",
            online = true,
        ),
        "default:workstation-codex" to AgentCard(
            id = "workstation-codex",
            namespace = "default",
            kind = "codex",
            host = "workstation",
            alias = "prism",
            online = true,
        ),
    )

    private val sampleGroups = listOf(
        GroupInfo(
            id = "default:koine-dev",
            namespace = "default",
            name = "koine-dev",
            alias = "Koine Dev",
            members = listOf("mac-claude", "workstation-codex"),
        ),
    )

    @Test
    fun chatBubbleMenuStarsAndUnstarsMessageAndShowsStarBadge() {
        val target = ChatTarget.Agent("default:mac-claude")
        val initialMsg = ChatMessage(
            id = "m1",
            peer = target.identity,
            direction = "received",
            from = target.identity,
            text = "Important deployment checklist",
            at = now.minusSeconds(60).toString(),
        )
        val key = StarredLogic.messageKey(initialMsg)
        val starLabel = instrumentation.targetContext.getString(R.string.starred_star_action)
        val unstarLabel = instrumentation.targetContext.getString(R.string.starred_unstar_action)

        composeRule.setContent {
            KoineTheme(darkTheme = false) {
                var messages by remember { mutableStateOf(listOf(initialMsg)) }
                ChatThreadScreen(
                    target = target,
                    title = "reef",
                    subtitle = "Online · MacBook Air",
                    isOnline = true,
                    group = null,
                    cards = sampleCards,
                    messages = messages,
                    failedMessages = emptyList(),
                    attachmentsEnabled = true,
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
                    onToggleStarMessage = { msg ->
                        messages = messages.map {
                            if (it.id == msg.id) {
                                it.copy(starredAt = if (it.isStarred) null else now.toString())
                            } else {
                                it
                            }
                        }
                    },
                )
            }
        }

        // Initially not starred
        composeRule.onNodeWithTag("msg_star_$key").assertDoesNotExist()

        // Star from message menu
        composeRule.onNodeWithTag("msg_menu_$key").performClick()
        composeRule.onNodeWithText(starLabel).performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("msg_star_$key").assertIsDisplayed()

        // Remove star from message menu
        composeRule.onNodeWithTag("msg_menu_$key").performClick()
        composeRule.onNodeWithText(unstarLabel).performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("msg_star_$key").assertDoesNotExist()
    }

    @Test
    fun starredListShowsAllFiltersByChatAndOpensOrUnstars() {
        val m1 = ChatMessage(
            id = "m1",
            peer = "default:mac-claude",
            direction = "received",
            from = "default:mac-claude",
            text = "Saved agent message",
            at = now.minusSeconds(120).toString(),
            starredAt = now.minusSeconds(30).toString(),
        )
        val m2 = ChatMessage(
            id = "g1",
            peer = "default:workstation-codex",
            direction = "received",
            from = "default:workstation-codex",
            group = "koine-dev",
            text = "Saved group decision",
            at = now.minusSeconds(240).toString(),
            starredAt = now.minusSeconds(60).toString(),
        )
        var openedId: String? = null
        var unstarredId: String? = null

        composeRule.setContent {
            KoineTheme(darkTheme = false) {
                var filter by remember { mutableStateOf<ChatTarget?>(null) }
                StarredMessagesScreen(
                    messages = listOf(m1, m2),
                    limit = 500,
                    filterChat = filter,
                    cards = sampleCards,
                    groups = sampleGroups,
                    isLoading = false,
                    errorMessage = null,
                    onSelectFilter = { filter = it },
                    onOpenMessage = { openedId = it.id },
                    onUnstarMessage = { unstarredId = it.id },
                    onRefresh = {},
                    onBack = {},
                )
            }
        }

        // Both shown under All chats
        composeRule.onNodeWithText("Saved agent message").assertIsDisplayed()
        composeRule.onNodeWithText("Saved group decision").assertIsDisplayed()

        // Filter to Koine Dev group
        composeRule.onNodeWithText("Koine Dev").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Saved group decision").assertIsDisplayed()
        composeRule.onNodeWithText("Saved agent message").assertDoesNotExist()

        // Tap opens message; star button unstars
        composeRule.onNodeWithText("Saved group decision").performClick()
        assertEquals("g1", openedId)
        composeRule.onNodeWithTag("unstar_btn_${StarredLogic.messageKey(m2)}").performClick()
        assertEquals("g1", unstarredId)
    }

    @Test
    fun historyViewShowsOlderNewerLatestControlsAndGap() {
        val target = ChatTarget.Agent("default:mac-claude")
        val oldStarred = ChatMessage(
            id = "old-1",
            peer = target.identity,
            direction = "received",
            from = target.identity,
            text = "Old starred note from last month",
            at = now.minusSeconds(86_400 * 30L).toString(),
            starredAt = now.toString(),
            gapBefore = true,
        )
        val olderLabel = instrumentation.targetContext.getString(R.string.starred_show_older)
        val newerLabel = instrumentation.targetContext.getString(R.string.starred_show_newer)
        val latestLabel = instrumentation.targetContext.getString(R.string.starred_latest_messages)

        composeRule.setContent {
            KoineTheme(darkTheme = false) {
                ChatThreadScreen(
                    target = target,
                    title = "reef",
                    subtitle = "Online · MacBook Air",
                    isOnline = true,
                    group = null,
                    cards = sampleCards,
                    messages = listOf(oldStarred),
                    failedMessages = emptyList(),
                    attachmentsEnabled = true,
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
                    isHistoryView = true,
                    moreBefore = true,
                    moreAfter = true,
                    highlightedMessageKey = StarredLogic.messageKey(oldStarred),
                )
            }
        }

        composeRule.onNodeWithText(olderLabel).assertIsDisplayed()
        composeRule.onNodeWithText(newerLabel).assertIsDisplayed()
        composeRule.onNodeWithText(latestLabel).assertIsDisplayed()
        composeRule.onNodeWithText("Old starred note from last month").assertIsDisplayed()
    }

    @Test
    fun highlightedMessageJumpsOnceAndAppendingNewMessageScrollsDown() {
        val target = ChatTarget.Agent("default:mac-claude")
        val initial = (0 until 30).map { i ->
            ChatMessage(
                id = "m$i",
                peer = target.identity,
                direction = "received",
                from = target.identity,
                text = "Live message number $i with enough text to occupy vertical space in the list",
                at = now.minusSeconds((30 - i) * 60L).toString(),
                starredAt = if (i == 0) now.toString() else null,
            )
        }
        var messagesState by mutableStateOf(initial)

        composeRule.setContent {
            KoineTheme(darkTheme = false) {
                ChatThreadScreen(
                    target = target,
                    title = "reef",
                    subtitle = "Online",
                    isOnline = true,
                    group = null,
                    cards = sampleCards,
                    messages = messagesState,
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
                    highlightedMessageKey = StarredLogic.messageKey(initial[0]),
                )
            }
        }

        // Initial jump lands on the highlighted starred message (m0)
        composeRule.onNodeWithText("Live message number 0", substring = true).assertIsDisplayed()

        // A new message arrives: must scroll down to it instead of jumping back to m0
        messagesState = messagesState + ChatMessage(
            id = "m30",
            peer = target.identity,
            direction = "received",
            from = target.identity,
            text = "Brand new arriving message 30",
            at = now.toString(),
        )
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Brand new arriving message 30").assertIsDisplayed()
    }

    @Test
    fun prependingOlderMessagesInHistoryViewKeepsReadingPosition() {
        val target = ChatTarget.Agent("default:mac-claude")
        val initial = (0 until 25).map { i ->
            ChatMessage(
                id = "h$i",
                peer = target.identity,
                direction = "received",
                from = target.identity,
                text = "History item $i with enough text to occupy vertical space",
                at = now.minusSeconds((100 - i) * 60L).toString(),
                starredAt = if (i == 20) now.toString() else null,
            )
        }
        var messagesState by mutableStateOf(initial)

        composeRule.setContent {
            KoineTheme(darkTheme = false) {
                ChatThreadScreen(
                    target = target,
                    title = "reef",
                    subtitle = "Online",
                    isOnline = true,
                    group = null,
                    cards = sampleCards,
                    messages = messagesState,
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
                    isHistoryView = true,
                    moreBefore = true,
                    moreAfter = true,
                    highlightedMessageKey = StarredLogic.messageKey(initial[20]),
                )
            }
        }

        // Initial jump lands on h20
        composeRule.onNodeWithText("History item 20", substring = true).assertIsDisplayed()

        // Prepend 10 older messages: h20 must remain visible in place
        val older = (0 until 10).map { i ->
            ChatMessage(
                id = "old$i",
                peer = target.identity,
                direction = "received",
                from = target.identity,
                text = "Older prepended item $i with enough text to occupy vertical space",
                at = now.minusSeconds((200 - i) * 60L).toString(),
            )
        }
        messagesState = older + messagesState
        composeRule.waitForIdle()
        composeRule.onNodeWithText("History item 20", substring = true).assertIsDisplayed()
    }

    @Test
    fun starringMessageOrStarEventDoesNotScrollChatToBottom() {
        val target = ChatTarget.Agent("default:mac-claude")
        val initial = (0 until 30).map { i ->
            ChatMessage(
                id = "s$i",
                peer = target.identity,
                direction = "received",
                from = target.identity,
                text = "Scroll check message $i with enough text to fill the viewport",
                at = now.minusSeconds((60 - i) * 60L).toString(),
            )
        }
        var messagesState by mutableStateOf(initial)
        val starLabel = instrumentation.targetContext.getString(R.string.starred_star_action)
        val key2 = StarredLogic.messageKey(initial[2])

        composeRule.setContent {
            KoineTheme(darkTheme = false) {
                ChatThreadScreen(
                    target = target,
                    title = "reef",
                    subtitle = "Online",
                    isOnline = true,
                    group = null,
                    cards = sampleCards,
                    messages = messagesState,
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
                    onToggleStarMessage = { msg ->
                        messagesState = messagesState.map {
                            if (it.id == msg.id) it.copy(starredAt = now.toString()) else it
                        }
                    },
                )
            }
        }

        // Initially at bottom (s29), scroll up to s2
        composeRule.onNodeWithTag("chat_thread_list").performScrollToIndex(2)
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Scroll check message 2 with", substring = true).assertIsDisplayed()
        composeRule.onNodeWithText("Scroll check message 29 with", substring = true).assertDoesNotExist()

        // Star s2 from its menu: must stay at s2, NOT jump to s29
        composeRule.onNodeWithTag("msg_menu_$key2").performClick()
        composeRule.onNodeWithText(starLabel).performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("msg_star_$key2").assertIsDisplayed()
        composeRule.onNodeWithText("Scroll check message 2 with", substring = true).assertIsDisplayed()
        composeRule.onNodeWithText("Scroll check message 29 with", substring = true).assertDoesNotExist()

        // Incoming SSE star change on s3: must also stay at s2, NOT jump to s29
        messagesState = StarredLogic.applyStarChange(
            messages = messagesState,
            openTarget = target,
            change = StarChangeEvent(
                peer = target.identity,
                direction = "received",
                id = "s3",
                starredAt = now.toString(),
            ),
        )
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Scroll check message 2 with", substring = true).assertIsDisplayed()
        composeRule.onNodeWithText("Scroll check message 29 with", substring = true).assertDoesNotExist()
    }

    @Test
    fun capture01StarredListLight() {
        renderStarredList(darkTheme = false, filename = "070_01_starred_list_light.png")
    }

    @Test
    fun capture02StarredListDark() {
        renderStarredList(darkTheme = true, filename = "070_02_starred_list_dark.png")
    }

    @Test
    fun capture03StarredBubbleLight() {
        renderStarredBubble(darkTheme = false, filename = "070_03_starred_bubble_light.png")
    }

    @Test
    fun capture04StarredBubbleDark() {
        renderStarredBubble(darkTheme = true, filename = "070_04_starred_bubble_dark.png")
    }

    private fun renderStarredList(darkTheme: Boolean, filename: String) {
        val items = listOf(
            ChatMessage(
                id = "m1",
                peer = "default:mac-claude",
                direction = "received",
                from = "default:mac-claude",
                text = "Recuerda comprobar el SHA-256 del certificado antes de publicar la release.",
                at = now.minusSeconds(1800).toString(),
                starredAt = now.minusSeconds(600).toString(),
            ),
            ChatMessage(
                id = "g1",
                peer = "default:workstation-codex",
                direction = "received",
                from = "default:workstation-codex",
                group = "koine-dev",
                text = "Acuerdo del grupo: mantener 500 destacados como límite por operador.",
                attachments = listOf(
                    MessageAttachment(key = "k1", name = "notas-release.md", size = 2048, available = true),
                ),
                at = now.minusSeconds(7200).toString(),
                starredAt = now.minusSeconds(3600).toString(),
            ),
            ChatMessage(
                id = "m2",
                peer = "default:mac-claude",
                direction = "sent",
                text = "Perfecto, lo dejo anotado para la 0.7.0.",
                at = now.minusSeconds(86_400).toString(),
                starredAt = now.minusSeconds(40_000).toString(),
            ),
        )
        composeRule.setContent {
            WithSpanishLocale {
                KoineTheme(darkTheme = darkTheme) {
                    StarredMessagesScreen(
                        messages = items,
                        limit = 500,
                        filterChat = null,
                        cards = sampleCards,
                        groups = sampleGroups,
                        isLoading = false,
                        errorMessage = null,
                        onSelectFilter = {},
                        onOpenMessage = {},
                        onUnstarMessage = {},
                        onRefresh = {},
                        onBack = {},
                    )
                }
            }
        }
        saveScreenshot(filename)
        composeRule.onNodeWithText("Mensajes destacados").assertIsDisplayed()
    }

    private fun renderStarredBubble(darkTheme: Boolean, filename: String) {
        val target = ChatTarget.Agent("default:mac-claude")
        val starredMsg = ChatMessage(
            id = "m1",
            peer = target.identity,
            direction = "received",
            from = target.identity,
            text = "Este mensaje está destacado y se conserva hasta que le quites la estrella.",
            at = now.minusSeconds(120).toString(),
            starredAt = now.minusSeconds(30).toString(),
        )
        val sentStarred = ChatMessage(
            id = "m2",
            peer = target.identity,
            direction = "sent",
            text = "Genial, también puedo destacar mis propios mensajes desde el menú.",
            at = now.minusSeconds(60).toString(),
            starredAt = now.minusSeconds(10).toString(),
        )
        composeRule.setContent {
            WithSpanishLocale {
                KoineTheme(darkTheme = darkTheme) {
                    ChatThreadScreen(
                        target = target,
                        title = "reef",
                        subtitle = "En línea · MacBook Air",
                        isOnline = true,
                        group = null,
                        cards = sampleCards,
                        messages = listOf(starredMsg, sentStarred),
                        failedMessages = emptyList(),
                        attachmentsEnabled = true,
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
                        favoritesSupported = true,
                        isFavorite = true,
                        highlightedMessageKey = StarredLogic.messageKey(starredMsg),
                    )
                }
            }
        }
        saveScreenshot(filename)
        composeRule.onNodeWithContentDescription("Destacado")
    }

    @Composable
    private fun WithSpanishLocale(content: @Composable () -> Unit) {
        val baseContext = LocalContext.current
        val baseDensity = LocalDensity.current
        val locale = Locale.forLanguageTag("es")
        val config = Configuration(baseContext.resources.configuration).apply {
            setLocale(locale)
            this.fontScale = 1.0f
        }
        val localizedContext = baseContext.createConfigurationContext(config)
        CompositionLocalProvider(
            LocalContext provides localizedContext,
            LocalConfiguration provides config,
            LocalDensity provides Density(density = baseDensity.density, fontScale = 1.0f),
            content = content,
        )
    }

    private fun saveScreenshot(filename: String) {
        composeRule.waitForIdle()
        Thread.sleep(600)
        val bitmap = instrumentation.uiAutomation.takeScreenshot() ?: return
        val dir = instrumentation.targetContext.getExternalFilesDir("screenshots")
            ?: instrumentation.targetContext.filesDir
        dir.mkdirs()
        FileOutputStream(File(dir, filename)).use { out ->
            bitmap.compress(Bitmap.CompressFormat.PNG, 100, out)
        }
        bitmap.recycle()
    }
}
