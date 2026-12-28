package dev.koine.android.ui.chats

import android.content.res.Configuration
import android.graphics.Bitmap
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.test.platform.app.InstrumentationRegistry
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.AgentConversationSummary
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.model.GroupConversationSummary
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.data.model.QuotaPause
import dev.koine.android.ui.MainShell
import dev.koine.android.ui.MainTab
import dev.koine.android.ui.components.ConnectionIndicator
import dev.koine.android.ui.theme.KoineTheme
import org.junit.Rule
import org.junit.Test
import java.io.File
import java.io.FileOutputStream
import java.time.Instant
import java.util.Locale

class ChatsRecencyScreenshotsTest {

    @get:Rule
    val composeRule = createComposeRule()

    private val now = Instant.parse("2026-12-28T11:30:00Z")
    private val nowMs = now.toEpochMilli()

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
            alias = "bloom",
            online = true,
            quotaPause = QuotaPause(
                since = now.minusSeconds(300).toString(),
                until = now.plusSeconds(2400).toString(),
                windows = listOf("5h"),
            ),
        ),
        "default:ser5-opencode" to AgentCard(
            id = "ser5-opencode",
            namespace = "default",
            kind = "opencode",
            host = "ser5",
            alias = "wisp",
            online = false,
        ),
    )

    private val hostLabels = mapOf(
        "macbook" to "MacBook Air",
        "cachyos" to "Workstation",
        "ser5" to "Home Server",
    )

    private val groups = listOf(
        GroupInfo(
            id = "default:equipo-movil",
            namespace = "default",
            name = "equipo-movil",
            description = "App Android y revisiones",
            members = listOf("mac-claude", "cachyos-codex"),
        ),
        GroupInfo(
            id = "default:docs",
            namespace = "default",
            name = "docs",
            description = "Documentación del proyecto",
            members = listOf("ser5-opencode"),
        ),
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
            unread = 2,
            lastText = "**Listo**: compilado el APK `0.4.0` y pasados los tests.",
            lastDirection = "received",
            lastFrom = "cachyos-codex",
        ),
        AgentConversationSummary(
            peer = "default:ser5-opencode",
            lastAt = now.minusSeconds(3600).toString(),
            unread = 0,
            lastText = "",
            lastDirection = "sent",
            lastFrom = "operator",
            lastFiles = 2,
        ),
    )

    private val groupSummaries = listOf(
        GroupConversationSummary(
            namespace = "default",
            name = "equipo-movil",
            lastAt = now.minusSeconds(60).toString(),
            unread = 1,
            lastText = "He subido las capturas en [claro y oscuro](https://example.com).",
            lastDirection = "received",
            lastFrom = "mac-claude",
        ),
    )

    private val favorites = setOf("group:default:equipo-movil")

    @Test
    fun capture01ChatsRecencyLight() = renderChats(dark = false, filename = "recency_01_chats_light.png")

    @Test
    fun capture02ChatsRecencyDark() = renderChats(dark = true, filename = "recency_02_chats_dark.png")

    @Test
    fun capture03ThreadFavoriteLight() = renderThread(dark = false, filename = "recency_03_thread_fav_light.png")

    @Test
    fun capture04ThreadFavoriteDark() = renderThread(dark = true, filename = "recency_04_thread_fav_dark.png")

    private fun renderChats(dark: Boolean, filename: String) {
        composeRule.setContent {
            WithLocale("es") {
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
                        groups = groups,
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
        saveScreenshot(filename)
    }

    private fun renderThread(dark: Boolean, filename: String) {
        val group = groups.first()
        composeRule.setContent {
            WithLocale("es") {
                KoineTheme(darkTheme = dark) {
                    ChatThreadScreen(
                        target = ChatTarget.Group(group.id, group.namespace, group.name),
                        title = group.displayName,
                        subtitle = "2 de 2 conectados",
                        isOnline = true,
                        group = group,
                        cards = cards,
                        messages = listOf(
                            ChatMessage(
                                id = "m1",
                                peer = "default:mac-claude",
                                direction = "received",
                                from = "default:mac-claude",
                                text = "He subido el bundle de `koined` con favoritos compartidos y vista previa.",
                                at = now.minusSeconds(120).toString(),
                                group = group.name,
                            ),
                            ChatMessage(
                                id = "m2",
                                peer = "default:mac-claude",
                                direction = "sent",
                                from = "operator",
                                text = "Perfecto, probado en claro y oscuro.",
                                at = now.minusSeconds(30).toString(),
                                group = group.name,
                            ),
                        ),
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
                        onToggleFavorite = {},
                    )
                }
            }
        }
        saveScreenshot(filename)
    }

    @Composable
    private fun WithLocale(languageTag: String, content: @Composable () -> Unit) {
        val baseContext = LocalContext.current
        val locale = Locale.forLanguageTag(languageTag)
        val config = Configuration(baseContext.resources.configuration).apply {
            setLocale(locale)
        }
        val localizedContext = baseContext.createConfigurationContext(config)
        CompositionLocalProvider(
            LocalContext provides localizedContext,
            LocalConfiguration provides config,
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
