package dev.koine.android.ui.chats

import android.content.res.Configuration
import android.graphics.Bitmap
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.swipeDown
import androidx.compose.ui.unit.Density
import androidx.test.platform.app.InstrumentationRegistry
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.AgentConversationSummary
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.model.GroupConversationSummary
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.data.model.GroupMode
import dev.koine.android.data.model.MessageAttachment
import dev.koine.android.data.model.QuotaPause
import dev.koine.android.ui.MainShell
import dev.koine.android.ui.MainTab
import dev.koine.android.ui.components.ConnectionIndicator
import dev.koine.android.ui.theme.KoineTheme
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import java.io.File
import java.io.FileOutputStream
import java.time.Instant
import java.util.Locale

class ChatTextSize045VerificationTest {

    @get:Rule
    val composeRule = createComposeRule()

    private val now = Instant.parse("2026-12-28T14:30:00Z")

    private val cards = mapOf(
        "default:mac-claude" to AgentCard(
            id = "mac-claude",
            namespace = "default",
            kind = "claude",
            host = "macbook",
            alias = "reef",
            online = true,
        ),
        "default:cachyos-codex" to AgentCard(
            id = "cachyos-codex",
            namespace = "default",
            kind = "codex",
            host = "cachyos",
            alias = "prism",
            online = true,
            quotaPause = QuotaPause(
                since = now.minusSeconds(300).toString(),
                until = now.plusSeconds(2400).toString(),
                windows = listOf("5h"),
            ),
        ),
        "default:thinkpad-antigravity" to AgentCard(
            id = "thinkpad-antigravity",
            namespace = "default",
            kind = "antigravity",
            host = "thinkpad",
            alias = "melon",
            online = true,
        ),
    )

    private val hostLabels = mapOf(
        "macbook" to "MacBook Air",
        "cachyos" to "Workstation",
        "thinkpad" to "ThinkPad P16s",
    )

    private val group = GroupInfo(
        id = "default:koine-development",
        namespace = "default",
        name = "koine-development",
        alias = "Koine Dev",
        description = "Desarrollo y entregas de Koine",
        members = listOf("mac-claude", "cachyos-codex", "thinkpad-antigravity"),
        mode = GroupMode(mentionsOnly = true),
    )

    private val approvals = listOf(
        ApprovalItem(
            id = "apr-1",
            agent = "default:mac-claude",
            tool = "Bash",
            summary = "cargo test --locked -p koined",
            cwd = "/workspace/koine",
            expiresAt = now.plusSeconds(84).toString(),
        ),
    )

    private val agentSummaries = listOf(
        AgentConversationSummary(
            peer = "default:cachyos-codex",
            lastAt = now.minusSeconds(180).toString(),
            unread = 12,
            lastText = "Compilación lista; en pausa hasta que se renueve la ventana de 5 h.",
            lastDirection = "received",
            lastFrom = "cachyos-codex",
        ),
        AgentConversationSummary(
            peer = "default:thinkpad-antigravity",
            lastAt = now.minusSeconds(900).toString(),
            unread = 0,
            lastText = "Tests e2e y APK release 0.4.5 verificados.",
            lastDirection = "sent",
            lastFrom = "operator",
        ),
    )

    private val groupSummaries = listOf(
        GroupConversationSummary(
            namespace = "default",
            name = "koine-development",
            lastAt = now.minusSeconds(60).toString(),
            unread = 3,
            lastText = "Revisad la nueva tipografía de los chats en claro y oscuro.",
            lastDirection = "received",
            lastFrom = "mac-claude",
        ),
    )

    private val favorites = setOf("group:default:koine-development")

    @Test
    fun verifyChatListLight100() = verifyChatList(dark = false, fontScale = 1.0f, filename = "v045_list_light_100.png")

    @Test
    fun verifyChatListDark100() = verifyChatList(dark = true, fontScale = 1.0f, filename = "v045_list_dark_100.png")

    @Test
    fun verifyChatListLight130() = verifyChatList(dark = false, fontScale = 1.3f, filename = "v045_list_light_130.png")

    @Test
    fun verifyChatListDark130() = verifyChatList(dark = true, fontScale = 1.3f, filename = "v045_list_dark_130.png")

    @Test
    fun verifyThreadLight100() = verifyThread(dark = false, fontScale = 1.0f, filename = "v045_thread_light_100.png")

    @Test
    fun verifyThreadDark100() = verifyThread(dark = true, fontScale = 1.0f, filename = "v045_thread_dark_100.png")

    @Test
    fun verifyThreadLight130() = verifyThread(dark = false, fontScale = 1.3f, filename = "v045_thread_light_130.png")

    @Test
    fun verifyThreadDark130() = verifyThread(dark = true, fontScale = 1.3f, filename = "v045_thread_dark_130.png")

    private fun verifyChatList(dark: Boolean, fontScale: Float, filename: String) {
        composeRule.setContent {
            WithLocaleAndFontScale(languageTag = "es", fontScale = fontScale) {
                KoineTheme(darkTheme = dark) {
                    MainShell(
                        username = "admin",
                        connectionIndicator = ConnectionIndicator.Live,
                        selectedTab = MainTab.Chats,
                        approvals = approvals,
                        cards = cards,
                        hostLabels = hostLabels,
                        agentSummaries = agentSummaries,
                        groupSummaries = groupSummaries,
                        groups = listOf(group),
                        favorites = favorites,
                        favoritesSupported = true,
                        isLoadingApprovals = false,
                        decidingIds = emptySet(),
                        errorMessage = null,
                        onSelectTab = {},
                        onRefreshApprovals = {},
                        onApprove = {},
                        onDeny = { _, _ -> },
                        onDismissError = {},
                        onLogout = {},
                    )
                }
            }
        }

        val pausedCard = composeRule.onNodeWithTag("chat_row_agent:default:cachyos-codex", useUnmergedTree = true)
            .assertIsDisplayed()
            .fetchSemanticsNode().boundsInRoot
        val pausedBadge = composeRule.onNodeWithText("En pausa", useUnmergedTree = true)
            .assertIsDisplayed()
            .fetchSemanticsNode().boundsInRoot
        val pausedPreview = composeRule.onNodeWithText("Compilación lista", substring = true, useUnmergedTree = true)
            .assertIsDisplayed()
            .fetchSemanticsNode().boundsInRoot
        val pausedUnread = composeRule.onNodeWithText("12", useUnmergedTree = true)
            .assertIsDisplayed()
            .fetchSemanticsNode().boundsInRoot
        val pausedTitle = composeRule.onNodeWithText("prism", useUnmergedTree = true)
            .assertIsDisplayed()
            .fetchSemanticsNode().boundsInRoot

        assertInside(pausedCard, pausedBadge, "En pausa badge inside row")
        assertInside(pausedCard, pausedPreview, "Preview inside row")
        assertInside(pausedCard, pausedUnread, "Unread counter inside row")
        assertInside(pausedCard, pausedTitle, "Title inside row")

        assertNoOverlap(pausedBadge, pausedPreview, "En pausa vs preview")
        assertNoOverlap(pausedBadge, pausedUnread, "En pausa vs unread counter")
        assertNoOverlap(pausedPreview, pausedUnread, "Preview vs unread counter")
        assertNoOverlap(pausedTitle, pausedBadge, "Title vs En pausa")

        val groupCard = composeRule.onNodeWithTag("chat_row_group:default:koine-development", useUnmergedTree = true)
            .assertIsDisplayed()
            .fetchSemanticsNode().boundsInRoot
        val mentionsTag = composeRule.onNodeWithText("Solo menciones", useUnmergedTree = true)
            .assertIsDisplayed()
            .fetchSemanticsNode().boundsInRoot
        val groupUnread = composeRule.onNodeWithText("3", useUnmergedTree = true)
            .assertIsDisplayed()
            .fetchSemanticsNode().boundsInRoot
        assertInside(groupCard, mentionsTag, "Solo menciones inside group card")
        assertNoOverlap(mentionsTag, groupUnread, "Solo menciones vs group unread")

        saveScreenshot(filename)
    }

    private fun verifyThread(dark: Boolean, fontScale: Float, filename: String) {
        val msgs = listOf(
            ChatMessage(
                id = "m1",
                peer = "default:mac-claude",
                from = "default:mac-claude",
                direction = "received",
                group = group.name,
                fyi = true,
                text = """
                    ## Entrega v0.4.5
                    He revisado los tamaños en `ChatTypography`:
                    - Mensajes a **16 sp** (interlineado 22)
                    > Nada cortado al 130 %
                    | Vista | Cuerpo | Meta |
                    | --- | --- | --- |
                    | Hilo | 16 sp | 12 sp |
                    | Lista | 14 sp | 12 sp |
                    ```bash
                    ./gradlew testDebugUnitTest
                    ```
                """.trimIndent(),
                attachments = listOf(
                    MessageAttachment(
                        key = "koine/default/mac-claude/m1/koine-0.4.5.bundle",
                        name = "koine-0.4.5.bundle",
                        size = 24_576,
                    ),
                ),
                at = now.minusSeconds(120).toString(),
            ),
            ChatMessage(
                id = "m2",
                peer = "default:thinkpad-antigravity",
                from = "operator",
                direction = "sent",
                group = group.name,
                peers = listOf("mac-claude", "thinkpad-antigravity"),
                text = "@reef @melon confirmado, la letra se lee mucho mejor.",
                at = now.minusSeconds(30).toString(),
            ),
        )

        composeRule.setContent {
            WithLocaleAndFontScale(languageTag = "es", fontScale = fontScale) {
                KoineTheme(darkTheme = dark) {
                    ChatThreadScreen(
                        target = ChatTarget.Group(group.id, group.namespace, group.name),
                        title = group.displayName,
                        subtitle = "3 de 3 conectados",
                        isOnline = true,
                        group = group,
                        cards = cards,
                        messages = msgs,
                        failedMessages = emptyList(),
                        attachmentsEnabled = true,
                        draftText = "@melon sube las capturas",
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
                        onToggleFavorite = {},
                    )
                }
            }
        }

        composeRule.onNodeWithTag("chat_composer_input", useUnmergedTree = true).assertIsDisplayed()
        composeRule.onNodeWithText("@reef @melon confirmado", substring = true, useUnmergedTree = true)
            .assertIsDisplayed()

        // Scroll to the top of the first message when 130% font scaling makes the thread taller than one screen
        composeRule.onNodeWithText("reef", useUnmergedTree = true).let { node ->
            runCatching { node.assertIsDisplayed() }.onFailure {
                composeRule.onNode(hasText("Entrega v0.4.5", substring = true), useUnmergedTree = true)
            }
        }
        // Scroll the thread LazyColumn up to show sender header, heading, list, quote, table, and code block
        composeRule.onNodeWithText("@reef @melon confirmado", substring = true, useUnmergedTree = true)
            .let {
                // Swipe down on the thread to reveal the top of m1 if scrolled to bottom
                val root = composeRule.onNodeWithText("Vista", useUnmergedTree = true)
                runCatching { composeRule.onNodeWithText("reef", useUnmergedTree = true).assertIsDisplayed() }
                    .onFailure {
                        composeRule.onNodeWithText("Vista", useUnmergedTree = true)
                            .performTouchInput { swipeDown(startY = top, endY = bottom + 600f) }
                    }
                root.assertIsDisplayed()
            }

        val senderBounds = composeRule.onNodeWithText("reef", useUnmergedTree = true)
            .assertIsDisplayed()
            .fetchSemanticsNode().boundsInRoot
        val fyiBounds = composeRule.onNodeWithText("Informativo", useUnmergedTree = true)
            .assertIsDisplayed()
            .fetchSemanticsNode().boundsInRoot
        assertNoOverlap(senderBounds, fyiBounds, "Sender name vs FYI badge")

        composeRule.onNodeWithText("Entrega v0.4.5", useUnmergedTree = true).assertIsDisplayed()

        saveScreenshot(filename)
    }

    private fun assertInside(outer: Rect, inner: Rect, label: String) {
        assertTrue(
            "$label out of bounds: inner=$inner outer=$outer",
            inner.left >= outer.left - 1f &&
                inner.top >= outer.top - 1f &&
                inner.right <= outer.right + 1f &&
                inner.bottom <= outer.bottom + 1f,
        )
    }

    private fun assertNoOverlap(a: Rect, b: Rect, label: String) {
        val shrunkA = Rect(a.left + 0.5f, a.top + 0.5f, a.right - 0.5f, a.bottom - 0.5f)
        val shrunkB = Rect(b.left + 0.5f, b.top + 0.5f, b.right - 0.5f, b.bottom - 0.5f)
        assertFalse("$label overlapped: a=$a b=$b", shrunkA.overlaps(shrunkB))
    }

    @Composable
    private fun WithLocaleAndFontScale(
        languageTag: String,
        fontScale: Float,
        content: @Composable () -> Unit,
    ) {
        val baseContext = LocalContext.current
        val baseDensity = LocalDensity.current
        val locale = Locale.forLanguageTag(languageTag)
        val config = Configuration(baseContext.resources.configuration).apply {
            setLocale(locale)
            this.fontScale = fontScale
        }
        val localizedContext = baseContext.createConfigurationContext(config)
        CompositionLocalProvider(
            LocalContext provides localizedContext,
            LocalConfiguration provides config,
            LocalDensity provides Density(density = baseDensity.density, fontScale = fontScale),
            content = content,
        )
    }

    private fun saveScreenshot(filename: String) {
        composeRule.waitForIdle()
        Thread.sleep(900)
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        var bitmap = instrumentation.uiAutomation.takeScreenshot()
        var attempts = 0
        while ((bitmap == null || isMostlyBlank(bitmap)) && attempts < 4) {
            bitmap?.recycle()
            Thread.sleep(700)
            bitmap = instrumentation.uiAutomation.takeScreenshot()
            attempts++
        }
        bitmap ?: return
        val dir = instrumentation.targetContext.getExternalFilesDir("screenshots")
            ?: instrumentation.targetContext.filesDir
        dir.mkdirs()
        FileOutputStream(File(dir, filename)).use { out ->
            bitmap.compress(Bitmap.CompressFormat.PNG, 100, out)
        }
        bitmap.recycle()
    }

    private fun isMostlyBlank(bitmap: Bitmap): Boolean {
        val sample = bitmap.getPixel(bitmap.width / 2, bitmap.height / 2)
        val topLeft = bitmap.getPixel(bitmap.width / 4, bitmap.height / 4)
        val bottomRight = bitmap.getPixel((bitmap.width * 3) / 4, (bitmap.height * 3) / 4)
        return sample == topLeft && sample == bottomRight
    }
}
