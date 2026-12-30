package dev.koine.android.ui

import android.content.res.Configuration
import android.graphics.Bitmap
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.unit.Density
import androidx.test.platform.app.InstrumentationRegistry
import dev.koine.android.KoineApplication
import dev.koine.android.data.launch.SessionOpenStatus
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.AgentConversationSummary
import dev.koine.android.data.model.AgentQuota
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.model.ConversationsActivityResponse
import dev.koine.android.data.model.GroupConversationSummary
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.data.model.GroupMode
import dev.koine.android.data.model.LauncherInfo
import dev.koine.android.data.model.LauncherSession
import dev.koine.android.data.model.QuotaWindow
import dev.koine.android.data.push.NotificationMessageLine
import dev.koine.android.ui.agents.QuotasScreen
import dev.koine.android.ui.agents.SessionsScreen
import dev.koine.android.ui.chats.ChatThreadScreen
import dev.koine.android.ui.components.ConnectionIndicator
import dev.koine.android.ui.settings.SettingsScreen
import dev.koine.android.ui.theme.KoineTheme
import org.junit.Rule
import org.junit.Test
import java.io.File
import java.io.FileOutputStream
import java.time.Instant
import java.util.Locale

class Android060ScreenshotsTest {

    @get:Rule
    val composeRule = createComposeRule()

    private val now = Instant.now()

    private val cards = mapOf(
        "default:mac-claude" to AgentCard(
            id = "mac-claude",
            namespace = "default",
            kind = "claude",
            host = "macbook",
            cwd = "/workspace/koine",
            alias = "reef",
            version = "0.30.0",
            online = true,
            quota = AgentQuota(
                source = "claude",
                plan = "Max",
                measuredAt = now.toString(),
                windows = listOf(QuotaWindow(id = "5h", label = "5h", remaining = 0.72)),
            ),
        ),
        "default:cachyos-codex" to AgentCard(
            id = "cachyos-codex",
            namespace = "default",
            kind = "codex",
            host = "cachyos",
            cwd = "/workspace/rust/koine",
            alias = "prism",
            version = "0.30.0",
            online = false,
            quota = AgentQuota(
                source = "codex",
                plan = "Pro",
                measuredAt = now.toString(),
                windows = listOf(QuotaWindow(id = "5h", label = "5h", remaining = 0.45)),
            ),
        ),
        "default:ser5-opencode" to AgentCard(
            id = "ser5-opencode",
            namespace = "default",
            kind = "opencode",
            host = "ser5",
            cwd = "/workspace/koine",
            alias = "lamp",
            version = "0.30.0",
            online = false,
        ),
    )

    private val hostLabels = mapOf(
        "macbook" to "MacBook Air",
        "cachyos" to "Workstation",
        "ser5" to "Home Server",
    )

    private val group = GroupInfo(
        id = "default:koine-dev",
        namespace = "default",
        name = "koine-dev",
        alias = "Koine Dev",
        members = listOf("cachyos-codex", "ser5-opencode"),
        mode = GroupMode(mentionsOnly = true),
    )

    private val agentSummaries = listOf(
        AgentConversationSummary(
            peer = "default:mac-claude",
            lastAt = now.minusSeconds(60).toString(),
            unread = 0,
            lastText = "Release v0.30.0 publicada.",
            lastDirection = "received",
            lastFrom = "mac-claude",
        ),
        AgentConversationSummary(
            peer = "default:cachyos-codex",
            lastAt = now.minusSeconds(120).toString(),
            unread = 1,
            lastText = "Mensaje sin leer de un agente desconectado.",
            lastDirection = "received",
            lastFrom = "cachyos-codex",
        ),
        AgentConversationSummary(
            peer = "default:ser5-opencode",
            lastAt = now.minusSeconds(300).toString(),
            unread = 0,
            lastText = "Ya leído y desconectado.",
            lastDirection = "received",
            lastFrom = "ser5-opencode",
        ),
    )

    private val groupSummaries = listOf(
        GroupConversationSummary(
            namespace = "default",
            name = "koine-dev",
            lastAt = now.minusSeconds(90).toString(),
            unread = 0,
            lastText = "Grupo visible aunque todos estén desconectados.",
            lastDirection = "received",
            lastFrom = "cachyos-codex",
        ),
    )

    @Test
    fun capture01Sessions() {
        val launchers = listOf(
            LauncherInfo(
                id = "default:cachyos-launcher",
                host = "cachyos",
                clients = listOf("claude", "codex", "antigravity"),
                projects = listOf(
                    "/workspace/rust/koine",
                    "/workspace/python/analytics",
                    "/workspace/web/portal",
                ),
                sessions = listOf(
                    LauncherSession(
                        name = "koine-claude-koine",
                        client = "claude",
                        project = "/workspace/rust/koine",
                        startedAt = now.minusSeconds(600).toString(),
                    ),
                ),
            ),
            LauncherInfo(
                id = "default:mac-launcher",
                host = "macbook",
                clients = listOf("claude"),
                projects = listOf("/workspace/koine"),
            ),
        )
        composeRule.setContent {
            WithSpanishLocale {
                KoineTheme(darkTheme = false) {
                    SessionsScreen(
                        launchers = launchers,
                        hostLabels = hostLabels,
                        isLoading = false,
                        isSubmitting = false,
                        errorMessage = null,
                        openStatus = SessionOpenStatus.Opened(
                            agentIdentity = "default:mac-claude",
                            agentDisplayName = "reef",
                            sessionName = "koine-claude-koine",
                        ),
                        onBack = {},
                        onRefresh = {},
                        onStartSession = { _, _, _, _ -> },
                        onOpenChat = {},
                        onDismissStatus = {},
                    )
                }
            }
        }
        saveScreenshot("060_01_sessions.png")
        composeRule.onNodeWithText("Workstation").assertIsDisplayed()
        composeRule.onNodeWithText("Ir al chat").assertIsDisplayed()
    }

    @Test
    fun capture02Settings() {
        composeRule.setContent {
            WithSpanishLocale {
                KoineTheme(darkTheme = false) {
                    SettingsScreen(
                        showOfflineAgents = false,
                        readAloudSpeed = 1.25f,
                        onToggleShowOfflineAgents = {},
                        onSelectReadAloudSpeed = {},
                        onBack = {},
                    )
                }
            }
        }
        saveScreenshot("060_02_settings.png")
        composeRule.onNodeWithText("Mostrar agentes desconectados").assertIsDisplayed()
        composeRule.onNodeWithText("1.25×").assertIsDisplayed()
    }

    @Test
    fun capture03ChatsOfflineHiddenAndShown() {
        renderMain(MainTab.Chats, showOffline = false, filename = "060_03_chats_offline_hidden.png")
        composeRule.onNodeWithText("reef").assertIsDisplayed()
        composeRule.onNodeWithText("prism").assertIsDisplayed() // unread stays visible
        composeRule.onNodeWithText("Koine Dev").assertIsDisplayed() // group stays visible
        composeRule.onNodeWithText("lamp").assertDoesNotExist() // offline read hidden
    }

    @Test
    fun capture04ChatsOfflineShown() {
        renderMain(MainTab.Chats, showOffline = true, filename = "060_04_chats_offline_shown.png")
        composeRule.onNodeWithText("lamp").assertIsDisplayed()
    }

    @Test
    fun capture05AgentsOfflineHidden() {
        renderMain(MainTab.Agents, showOffline = false, filename = "060_05_agents_offline_hidden.png")
        composeRule.onNodeWithText("reef").assertIsDisplayed()
        composeRule.onNodeWithText("lamp").assertDoesNotExist()
    }

    @Test
    fun capture06AgentsOfflineShown() {
        renderMain(MainTab.Agents, showOffline = true, filename = "060_06_agents_offline_shown.png")
        composeRule.onNodeWithText("lamp").assertIsDisplayed()
    }

    @Test
    fun capture07QuotasOfflineHidden() {
        renderQuotas(showOffline = false, filename = "060_07_quotas_offline_hidden.png")
        composeRule.onNodeWithText("reef").assertIsDisplayed()
        composeRule.onNodeWithText("prism").assertDoesNotExist()
    }

    @Test
    fun capture08QuotasOfflineShown() {
        renderQuotas(showOffline = true, filename = "060_08_quotas_offline_shown.png")
        composeRule.onNodeWithText("prism").assertIsDisplayed()
    }

    @Test
    fun capture09ChatHeaderLight() {
        renderChatHeader(darkTheme = false, filename = "060_09_chat_header_light.png")
        composeRule.onNodeWithText("reef").assertIsDisplayed()
    }

    @Test
    fun capture10ChatHeaderDark() {
        renderChatHeader(darkTheme = true, filename = "060_10_chat_header_dark.png")
        composeRule.onNodeWithText("reef").assertIsDisplayed()
    }

    @Test
    fun capture11NotificationShade() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val app = instrumentation.targetContext.applicationContext as KoineApplication
        val notifications = app.messageNotifications
        val agent = ChatTarget.Agent("default:mac-claude")
        val activity = ConversationsActivityResponse(
            agents = listOf(
                AgentConversationSummary(
                    peer = agent.identity,
                    lastAt = now.toString(),
                    unread = 2,
                    lastText = "Release 0.6.0 lista para pruebas.",
                    lastFrom = agent.identity,
                ),
            ),
        )
        val previews = mapOf(
            agent.key to listOf(
                NotificationMessageLine("reef", "Cabecera con icono de cliente aplicada.", now.minusSeconds(15).toEpochMilli()),
                NotificationMessageLine("reef", "Release 0.6.0 lista para pruebas.", now.toEpochMilli()),
            ),
        )
        notifications.clear()
        try {
            notifications.reconcile(notifications.beginFetch(), activity, push = true, previews = previews)
            Thread.sleep(600)
            instrumentation.uiAutomation.executeShellCommand("cmd statusbar expand-notifications").close()
            Thread.sleep(1000)
            saveScreenshot("060_11_notification.png")
        } finally {
            instrumentation.uiAutomation.executeShellCommand("cmd statusbar collapse").close()
            notifications.clear()
        }
    }

    private fun renderChatHeader(darkTheme: Boolean, filename: String) {
        val target = ChatTarget.Agent("default:mac-claude")
        val sampleMessages = listOf(
            ChatMessage(
                id = "m1",
                direction = "received",
                peer = target.identity,
                from = target.identity,
                text = "Cabecera del chat 1:1 con icono del cliente junto al nombre.",
                at = now.minusSeconds(90).toString(),
            ),
            ChatMessage(
                id = "m2",
                direction = "sent",
                peer = target.identity,
                text = "Perfecto, se ve limpio en claro y oscuro.",
                at = now.minusSeconds(30).toString(),
            ),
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
                        cards = cards,
                        messages = sampleMessages,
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
                    )
                }
            }
        }
        saveScreenshot(filename)
    }

    private fun renderMain(tab: MainTab, showOffline: Boolean, filename: String) {
        composeRule.setContent {
            WithSpanishLocale {
                KoineTheme(darkTheme = false) {
                    MainShell(
                        username = "admin",
                        connectionIndicator = ConnectionIndicator.Live,
                        selectedTab = tab,
                        approvals = emptyList(),
                        cards = cards,
                        hostLabels = hostLabels,
                        adminAgents = emptyList(),
                        isLoadingApprovals = false,
                        decidingIds = emptySet(),
                        errorMessage = null,
                        agentSummaries = agentSummaries,
                        groupSummaries = groupSummaries,
                        groups = listOf(group),
                        isLoadingChats = false,
                        showOfflineAgents = showOffline,
                        onSelectTab = {},
                        onRefreshApprovals = {},
                        onApprove = {},
                        onDeny = { _, _ -> },
                        onDismissError = {},
                        onRefreshChats = {},
                        onRefreshAgents = {},
                        onOpenChat = {},
                        onOpenDevices = {},
                        onLogout = {},
                    )
                }
            }
        }
        saveScreenshot(filename)
    }

    private fun renderQuotas(showOffline: Boolean, filename: String) {
        composeRule.setContent {
            WithSpanishLocale {
                KoineTheme(darkTheme = false) {
                    QuotasScreen(
                        cards = cards,
                        adminAgents = emptyList(),
                        hostLabels = hostLabels,
                        onBack = {},
                        onRefresh = {},
                        approvals = emptyList(),
                        showOfflineAgents = showOffline,
                        onOpenSettings = {},
                        nowMs = now.toEpochMilli(),
                    )
                }
            }
        }
        saveScreenshot(filename)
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
        val instrumentation = InstrumentationRegistry.getInstrumentation()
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
