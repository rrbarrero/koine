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
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.model.FailedOutgoingMessage
import dev.koine.android.data.model.GroupConversationSummary
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.data.model.GroupMode
import dev.koine.android.data.model.MessageAttachment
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

class ChatsScreenshotsTest {

    @get:Rule
    val composeRule = createComposeRule()

    private val nowIso = Instant.now().minusSeconds(120).toString()
    private val earlierIso = Instant.now().minusSeconds(900).toString()

    private val cards = mapOf(
        "default:cachyos-codex" to AgentCard(
            id = "cachyos-codex",
            namespace = "default",
            kind = "codex",
            host = "cachyos-x8664",
            alias = "bloom",
            online = true,
        ),
        "default:ser5-opencode" to AgentCard(
            id = "ser5-opencode",
            namespace = "default",
            kind = "opencode",
            host = "ser5",
            alias = "wisp",
            online = true,
        ),
        "default:mac-claude" to AgentCard(
            id = "mac-claude",
            namespace = "default",
            kind = "claude",
            host = "macbook",
            alias = "reef",
            online = false,
        ),
    )

    private val hostLabels = mapOf(
        "cachyos-x8664" to "Workstation",
        "ser5" to "Home Server",
        "macbook" to "MacBook Air",
    )

    private val group = GroupInfo(
        id = "default:koine-dev",
        namespace = "default",
        name = "koine-dev",
        alias = "Koine Dev",
        members = listOf("cachyos-codex", "ser5-opencode", "mac-claude"),
        mode = GroupMode(mentionsOnly = true),
    )

    private val agentSummaries = listOf(
        AgentConversationSummary(peer = "default:cachyos-codex", lastAt = nowIso, unread = 2),
        AgentConversationSummary(peer = "default:ser5-opencode", lastAt = earlierIso, unread = 0),
    )

    private val groupSummaries = listOf(
        GroupConversationSummary(namespace = "default", name = "koine-dev", lastAt = nowIso, unread = 1),
    )

    @Test
    fun capture01ChatListLight() {
        renderChatList(dark = false, filename = "chat_01_list_light.png")
    }

    @Test
    fun capture02ChatListDark() {
        renderChatList(dark = true, filename = "chat_02_list_dark.png")
    }

    @Test
    fun capture03ThreadCodeAndAttachmentLight() {
        renderCodeAndAttachmentThread(dark = false, filename = "chat_03_thread_code_att_light.png")
    }

    @Test
    fun capture04ThreadCodeAndAttachmentDark() {
        renderCodeAndAttachmentThread(dark = true, filename = "chat_04_thread_code_att_dark.png")
    }

    @Test
    fun capture05GroupMentionsLight() {
        renderGroupMentions(dark = false, filename = "chat_05_group_mentions_light.png")
    }

    @Test
    fun capture06GroupMentionsDark() {
        renderGroupMentions(dark = true, filename = "chat_06_group_mentions_dark.png")
    }

    @Test
    fun capture07FailedSendRetryLight() {
        renderFailedSend(dark = false, filename = "chat_07_failed_retry_light.png")
    }

    @Test
    fun capture08FailedSendRetryDark() {
        renderFailedSend(dark = true, filename = "chat_08_failed_retry_dark.png")
    }

    private fun renderChatList(dark: Boolean, filename: String) {
        composeRule.setContent {
            WithLocale("es") {
                KoineTheme(darkTheme = dark) {
                    MainShell(
                        username = "admin",
                        connectionIndicator = ConnectionIndicator.Live,
                        selectedTab = MainTab.Chats,
                        approvals = emptyList(),
                        cards = cards,
                        hostLabels = hostLabels,
                        isLoadingApprovals = false,
                        decidingIds = emptySet(),
                        errorMessage = null,
                        agentSummaries = agentSummaries,
                        groupSummaries = groupSummaries,
                        groups = listOf(group),
                        isLoadingChats = false,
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

    private fun renderCodeAndAttachmentThread(dark: Boolean, filename: String) {
        val target = ChatTarget.Agent("default:cachyos-codex")
        val msgs = listOf(
            ChatMessage(
                id = "m1",
                peer = "default:cachyos-codex",
                direction = "sent",
                text = "Pásame el estado de los tests y el informe de cobertura.",
                at = earlierIso,
            ),
            ChatMessage(
                id = "m2",
                peer = "default:cachyos-codex",
                direction = "received",
                text = "Todos los tests de `koined` en verde:\n```bash\ncargo test --locked -p koined\n# test result: ok. 84 passed; 0 failed\n```\nTe adjunto el resumen completo.",
                attachments = listOf(
                    MessageAttachment(
                        key = "koine/default/cachyos-codex/m2/test-report.md",
                        name = "test-report.md",
                        size = 18_420,
                    ),
                ),
                at = nowIso,
            ),
            ChatMessage(
                id = "m3",
                peer = "default:cachyos-codex",
                direction = "received",
                text = "Copia informativa: build de CI completado sin avisos.",
                fyi = true,
                at = nowIso,
            ),
        )
        composeRule.setContent {
            WithLocale("es") {
                KoineTheme(darkTheme = dark) {
                    ChatThreadScreen(
                        target = target,
                        title = "bloom",
                        subtitle = "Conectado · Workstation",
                        isOnline = true,
                        group = null,
                        cards = cards,
                        messages = msgs,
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
                    )
                }
            }
        }
        saveScreenshot(filename)
    }

    private fun renderGroupMentions(dark: Boolean, filename: String) {
        val target = ChatTarget.Group(group.id, group.namespace, group.name)
        val msgs = listOf(
            ChatMessage(
                id = "g1",
                peer = "default:cachyos-codex",
                direction = "sent",
                text = "@bloom @wisp coordinad la prueba de SSE en dev.",
                group = "koine-dev",
                peers = listOf("cachyos-codex", "ser5-opencode"),
                at = earlierIso,
            ),
            ChatMessage(
                id = "g2",
                peer = "default:cachyos-codex",
                from = "default:cachyos-codex",
                direction = "received",
                text = "Recibido, levanto `koined` en modo dev y confirmo en cuanto esté listo.",
                group = "koine-dev",
                at = nowIso,
            ),
        )
        composeRule.setContent {
            WithLocale("es") {
                KoineTheme(darkTheme = dark) {
                    ChatThreadScreen(
                        target = target,
                        title = "Koine Dev",
                        subtitle = "2 de 3 conectados",
                        isOnline = true,
                        group = group,
                        cards = cards,
                        messages = msgs,
                        failedMessages = emptyList(),
                        attachmentsEnabled = true,
                        draftText = "@bloom @reef revisad el último commit",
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
                    )
                }
            }
        }
        saveScreenshot(filename)
    }

    private fun renderFailedSend(dark: Boolean, filename: String) {
        val target = ChatTarget.Agent("default:ser5-opencode")
        val msgs = listOf(
            ChatMessage(
                id = "f1",
                peer = "default:ser5-opencode",
                direction = "received",
                text = "Listo para desplegar la nueva versión cuando confirmes.",
                at = earlierIso,
            ),
        )
        val failed = listOf(
            FailedOutgoingMessage(
                localId = "fail-1",
                target = target,
                text = "Adelante, despliega en staging y avísame con los logs.",
                attachments = emptyList(),
                errorMessage = "No se pudo conectar con el servidor.",
                createdAtIso = nowIso,
            ),
        )
        composeRule.setContent {
            WithLocale("es") {
                KoineTheme(darkTheme = dark) {
                    ChatThreadScreen(
                        target = target,
                        title = "wisp",
                        subtitle = "Conectado · Home Server",
                        isOnline = true,
                        group = null,
                        cards = cards,
                        messages = msgs,
                        failedMessages = failed,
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
        Thread.sleep(800)
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        var bitmap = instrumentation.uiAutomation.takeScreenshot()
        if (bitmap == null || isMostlyBlank(bitmap)) {
            bitmap?.recycle()
            Thread.sleep(900)
            bitmap = instrumentation.uiAutomation.takeScreenshot()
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
        return sample == topLeft && sample == bottomRight && sample == android.graphics.Color.WHITE
    }
}
